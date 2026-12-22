//! VideoToolbox hardware H.264, tuned for latency: no B-frames, no look-ahead, keyframes on demand.

use std::ptr::{self, NonNull};
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid,
    kCMVideoCodecType_H264,
};
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_video_toolbox::*;
use tokio::sync::mpsc::UnboundedSender;

use super::{EncodedFrame, HostTime};

const BITRATE: i64 = 12_000_000;
const START_CODE: [u8; 4] = [0, 0, 0, 1];

pub struct Encoder {
    state: Mutex<State>,
}

struct State {
    // Unbounded because dropping one P-frame corrupts every later one. The reader only does
    // non-blocking UDP sends, so it cannot fall behind. `None` once the source has ended.
    output: Option<UnboundedSender<EncodedFrame>>,
    session: Option<CompressionSession>,
    last_image: Option<CFRetained<CVPixelBuffer>>,
    last_time: Option<HostTime>,
}

// SAFETY: CoreVideo and VideoToolbox objects may be used from any thread; the mutex serialises us.
unsafe impl Send for State {}

impl Encoder {
    pub fn new(output: UnboundedSender<EncodedFrame>) -> Self {
        let state = State { output: Some(output), session: None, last_image: None, last_time: None };
        Self { state: Mutex::new(state) }
    }

    pub fn encode(&self, image: &CVPixelBuffer, captured_at: HostTime) -> Result<()> {
        self.state.lock().unwrap().encode(image, captured_at, false)
    }

    /// Re-encodes the last image as a keyframe. ScreenCaptureKit is silent while the screen is
    /// still, so waiting for the next frame could leave a viewer on a broken picture.
    pub fn refresh(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        match state.last_image.clone() {
            Some(image) => state.encode(&image, HostTime::now(), true),
            None => Ok(()),
        }
    }

    /// The source has ended. The receiver sees its channel close.
    pub fn finish(&self) {
        self.state.lock().unwrap().output = None;
    }
}

impl State {
    fn encode(&mut self, image: &CVPixelBuffer, captured_at: HostTime, keyframe: bool) -> Result<()> {
        let Some(output) = self.output.clone() else { return Ok(()) };
        let size = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
        if self.session.as_ref().is_none_or(|s| s.size != size) {
            self.session = Some(CompressionSession::new(size)?);
        }
        // A refresh is stamped "now", which can be later than a frame already in flight.
        let captured_at = self.last_time.map_or(captured_at, |last| captured_at.max(HostTime(last.0 + 1)));
        self.last_time = Some(captured_at);
        self.last_image = Some(unsafe { CFRetained::retain(NonNull::from(image)) });

        let session = self.session.as_ref().expect("created above");
        session.encode(image, captured_at, keyframe, output)
    }
}

struct CompressionSession {
    size: (usize, usize),
    raw: CFRetained<VTCompressionSession>,
}

impl CompressionSession {
    fn new(size: (usize, usize)) -> Result<Self> {
        let on: &CFType = CFBoolean::new(true);
        let off: &CFType = CFBoolean::new(false);
        let mut raw = ptr::null_mut();
        let raw = unsafe {
            let spec = CFDictionary::from_slices(
                &[
                    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
                    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
                ],
                &[on, on],
            );
            let status = VTCompressionSession::create(
                None,
                size.0 as i32,
                size.1 as i32,
                kCMVideoCodecType_H264,
                Some(spec.as_opaque()),
                None,
                None,
                None,
                ptr::null_mut(),
                NonNull::from(&mut raw),
            );
            ensure!(status == 0, "VTCompressionSessionCreate failed: {status}");
            CFRetained::from_raw(NonNull::new(raw).context("no compression session")?)
        };
        let session = Self { size, raw };
        unsafe {
            session.set(kVTCompressionPropertyKey_RealTime, on)?;
            session.set(kVTCompressionPropertyKey_AllowFrameReordering, off)?;
            session.set(
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel,
            )?;
            session.set(kVTCompressionPropertyKey_AverageBitRate, &CFNumber::new_i64(BITRATE))?;
            session.set(kVTCompressionPropertyKey_ExpectedFrameRate, &CFNumber::new_i32(60))?;
            // Keyframes are large; send them only when the receiver asks.
            session.set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &CFNumber::new_i32(i32::MAX))?;
        }
        Ok(session)
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<()> {
        let status = unsafe { VTSessionSetProperty(&self.raw, key, Some(value)) };
        ensure!(status == 0, "setting {key} failed: {status}");
        Ok(())
    }

    fn encode(
        &self,
        image: &CVPixelBuffer,
        captured_at: HostTime,
        keyframe: bool,
        output: UnboundedSender<EncodedFrame>,
    ) -> Result<()> {
        let on_encoded = RcBlock::new(move |status, _flags, sample: *mut CMSampleBuffer| {
            let encoded = unsafe { sample.as_ref() }
                .context("frame dropped by the encoder")
                .and_then(|sample| unsafe { annex_b(sample) });
            match encoded {
                // The receiver is gone once the viewer leaves. That is not an error.
                Ok(data) => drop(output.send(EncodedFrame { data, captured_at })),
                Err(error) => eprintln!("encode failed ({status}): {error:#}"),
            }
        });
        let status = unsafe {
            let force_key = keyframe.then(|| {
                let value: &CFType = CFBoolean::new(true);
                CFDictionary::from_slices(&[kVTEncodeFrameOptionKey_ForceKeyFrame], &[value])
            });
            self.raw.encode_frame_with_output_handler(
                image,
                captured_at.to_cm(),
                kCMTimeInvalid,
                force_key.as_ref().map(|d| d.as_opaque()),
                ptr::null_mut(),
                RcBlock::as_ptr(&on_encoded),
            )
        };
        ensure!(status == 0, "VTCompressionSessionEncodeFrame failed: {status}");
        Ok(())
    }
}

impl Drop for CompressionSession {
    fn drop(&mut self) {
        unsafe { self.raw.invalidate() }
    }
}

/// VideoToolbox emits length-prefixed NAL units and keeps SPS/PPS out of band. WebRTC wants start
/// codes, with SPS/PPS in front of every keyframe.
unsafe fn annex_b(sample: &CMSampleBuffer) -> Result<Vec<u8>> {
    let block = unsafe { sample.data_buffer() }.context("no data buffer")?;
    let mut avcc = vec![0u8; unsafe { block.data_length() }];
    let destination = NonNull::from(avcc.as_mut_slice()).cast();
    let status = unsafe { block.copy_data_bytes(0, avcc.len(), destination) };
    ensure!(status == 0, "CMBlockBufferCopyDataBytes failed: {status}");

    let mut out = Vec::with_capacity(avcc.len() + 64);
    if contains_idr(&avcc) {
        let format = unsafe { sample.format_description() }.context("no format description")?;
        for index in 0..2 {
            let (mut set, mut len) = (ptr::null(), 0);
            let status = unsafe {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    &format,
                    index,
                    &mut set,
                    &mut len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            ensure!(status == 0 && !set.is_null(), "no H.264 parameter set {index}: {status}");
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(set, len) });
        }
    }
    for nal in nal_units(&avcc) {
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(nal);
    }
    Ok(out)
}

fn contains_idr(avcc: &[u8]) -> bool {
    nal_units(avcc).any(|nal| nal.first().is_some_and(|header| header & 0x1f == 5))
}

/// Splits a buffer of `u32 length | NAL unit` records. Stops at the first truncated record.
fn nal_units(mut avcc: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (len, rest) = avcc.split_first_chunk::<4>()?;
        let (nal, rest) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        avcc = rest;
        Some(nal)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_length_prefixed_nal_units_and_stops_at_truncation() {
        let avcc = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x41, 0, 0, 0, 9, 0x01];
        let nals: Vec<_> = nal_units(&avcc).collect();
        assert_eq!(nals, [&[0x65, 0xaa][..], &[0x41][..]]);
        assert!(contains_idr(&avcc));
        assert!(!contains_idr(&avcc[6..]));
    }
}
