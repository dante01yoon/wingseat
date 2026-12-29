//! VideoToolbox hardware H.264, tuned for latency: no B-frames, no look-ahead, keyframes on demand.

use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid,
    kCMVideoCodecType_H264,
};
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_video_toolbox::*;
use tokio::sync::mpsc::{Sender, error::TrySendError};

use super::{EncodedFrame, HostTime};

/// How often a picture that stands still is sent again after a change. It gets sharper each time, and
/// a browser may show a frame only once the next one arrives.
const REPEATS: u32 = 60;
/// The encoder saves up bitrate while nothing changes, and would spend it on a frame that a slow
/// network needs seconds for. So the time from frame to frame is never longer than this for it.
const MAX_STEP_US: u64 = 33_000;
/// The quantizer that a coarse frame has at least, of 51 at most. At 1 Mbit/s, it makes a keyframe of grainy
/// video 34 kB instead of 128.
const COARSE: i32 = 40;
const START_CODE: [u8; 4] = [0, 0, 0, 1];

pub struct Encoder {
    state: Mutex<State>,
}

struct State {
    /// `None` once the source has ended.
    output: Option<Arc<Output>>,
    session: Option<CompressionSession>,
    last_image: Option<CFRetained<CVPixelBuffer>>,
    last_time: Option<HostTime>,
    /// The encoder's own time, for its rate control.
    encoder_time: HostTime,
    /// Left for the last image.
    repeats: u32,
    /// In bits per second.
    bitrate: i64,
    coarse: bool,
}

// SAFETY: CoreVideo and VideoToolbox objects may be used from any thread; the mutex serialises us.
unsafe impl Send for State {}

/// Where encoded frames go. Every frame builds on the one before, so once one is dropped the rest
/// are useless until the next keyframe.
struct Output {
    frames: Sender<EncodedFrame>,
    needs_keyframe: AtomicBool,
}

impl Output {
    fn send(&self, frame: EncodedFrame, is_keyframe: bool) {
        if self.needs_keyframe.load(Ordering::Relaxed) && !is_keyframe {
            return;
        }
        // The receiver is gone once the viewer leaves. That is not an error.
        let is_full = matches!(self.frames.try_send(frame), Err(TrySendError::Full(_)));
        // Otherwise it stays as it is: `hold` may have asked for one just now.
        if is_full || is_keyframe {
            self.needs_keyframe.store(is_full, Ordering::Relaxed);
        }
    }
}

impl Encoder {
    pub fn new(frames: Sender<EncodedFrame>, bitrate: i64) -> Self {
        let output = Arc::new(Output { frames, needs_keyframe: AtomicBool::new(false) });
        let state = State {
            output: Some(output),
            session: None,
            last_image: None,
            last_time: None,
            encoder_time: HostTime(0),
            repeats: 0,
            bitrate,
            coarse: false,
        };
        Self { state: Mutex::new(state) }
    }

    pub fn encode(&self, image: &CVPixelBuffer, captured_at: HostTime) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        state.repeats = REPEATS;
        state.encode(image, captured_at, false)
    }

    /// Sends the last image again if there was none since `before`, a few times.
    pub fn repeat(&self, before: HostTime) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        match state.last_image.clone() {
            Some(image) if state.takes_repeat(before) => state.encode(&image, HostTime::now(), false),
            _ => Ok(()),
        }
    }

    /// Re-encodes the last image as a keyframe. ScreenCaptureKit is silent while the screen is
    /// still, so waiting for the next frame could leave a viewer on a broken picture.
    pub fn refresh(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let Some(image) = state.last_image.clone() else { return Ok(()) };
        state.repeats = REPEATS;
        state.encode(&image, HostTime::now(), true)
    }

    /// Drops every frame until the next [`refresh`](Self::refresh).
    pub fn hold(&self) {
        if let Some(output) = &self.state.lock().unwrap().output {
            output.needs_keyframe.store(true, Ordering::Relaxed);
        }
    }

    /// From the next frame on.
    pub fn set_bitrate(&self, bitrate: i64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        state.bitrate = bitrate;
        state.session.as_ref().map_or(Ok(()), |session| session.set_bitrate(bitrate))
    }

    /// Less detail than the bitrate allows, from the next frame on. Left to itself, the encoder makes a
    /// keyframe that a slow network needs a second for.
    pub fn set_coarse(&self, coarse: bool) {
        let mut state = self.state.lock().unwrap();
        if state.coarse != coarse
            && let Some(session) = &state.session
        {
            let qp = CFNumber::new_i32(if coarse { COARSE } else { 0 });
            // Without it the picture only takes longer to come back.
            let _ = session.set(unsafe { kVTCompressionPropertyKey_MinAllowedFrameQP }, &qp);
            state.coarse = coarse;
        }
    }

    /// Whether frames were dropped because nobody took them. [`refresh`](Self::refresh) recovers.
    pub fn is_behind(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.output.as_ref().is_some_and(|output| output.needs_keyframe.load(Ordering::Relaxed))
    }

    /// The source has ended. The receiver sees its channel close.
    pub fn finish(&self) {
        self.state.lock().unwrap().output = None;
    }
}

impl State {
    fn takes_repeat(&mut self, before: HostTime) -> bool {
        let is_due = self.repeats > 0 && self.last_time.is_some_and(|last| last <= before);
        self.repeats -= u32::from(is_due);
        is_due
    }

    fn encode(&mut self, image: &CVPixelBuffer, captured_at: HostTime, keyframe: bool) -> Result<()> {
        let Some(output) = self.output.clone() else { return Ok(()) };
        let size = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
        if self.session.as_ref().is_none_or(|s| s.size != size) {
            self.session = Some(CompressionSession::new(size, self.bitrate)?);
        }
        // A refresh is stamped "now", which can be later than a frame already in flight.
        let captured_at = self.last_time.map_or(captured_at, |last| captured_at.max(HostTime(last.0 + 1)));
        let step = self.last_time.map_or(1, |last| (captured_at.0 - last.0).min(MAX_STEP_US));
        self.encoder_time.0 += step;
        self.last_time = Some(captured_at);
        self.last_image = Some(unsafe { CFRetained::retain(NonNull::from(image)) });

        let session = self.session.as_ref().expect("created above");
        session.encode(image, captured_at, self.encoder_time, keyframe, output)
    }
}

struct CompressionSession {
    size: (usize, usize),
    raw: CFRetained<VTCompressionSession>,
}

impl CompressionSession {
    fn new(size: (usize, usize), bitrate: i64) -> Result<Self> {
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
            session.set_bitrate(bitrate)?;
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

    fn set_bitrate(&self, bitrate: i64) -> Result<()> {
        self.set(unsafe { kVTCompressionPropertyKey_AverageBitRate }, &CFNumber::new_i64(bitrate))
    }

    fn encode(
        &self,
        image: &CVPixelBuffer,
        captured_at: HostTime,
        encoder_time: HostTime,
        keyframe: bool,
        output: Arc<Output>,
    ) -> Result<()> {
        let on_encoded = RcBlock::new(move |status, _flags, sample: *mut CMSampleBuffer| {
            // The rate control leaves frames out to stay within a low bitrate.
            if status == 0 && sample.is_null() {
                return;
            }
            let encoded = unsafe { sample.as_ref() }
                .context("frame dropped by the encoder")
                .and_then(|sample| unsafe { annex_b(sample) });
            match encoded {
                Ok((data, is_keyframe)) => output.send(EncodedFrame { data, captured_at }, is_keyframe),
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
                encoder_time.to_cm(),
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
/// codes, with SPS/PPS in front of every keyframe. Also says whether this is one.
unsafe fn annex_b(sample: &CMSampleBuffer) -> Result<(Vec<u8>, bool)> {
    let block = unsafe { sample.data_buffer() }.context("no data buffer")?;
    let mut avcc = vec![0u8; unsafe { block.data_length() }];
    let destination = NonNull::from(avcc.as_mut_slice()).cast();
    let status = unsafe { block.copy_data_bytes(0, avcc.len(), destination) };
    ensure!(status == 0, "CMBlockBufferCopyDataBytes failed: {status}");

    let mut out = Vec::with_capacity(avcc.len() + 64);
    let is_keyframe = contains_idr(&avcc);
    if is_keyframe {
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
    Ok((out, is_keyframe))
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
    fn after_a_dropped_frame_only_a_keyframe_gets_through() {
        let (frames, mut received) = tokio::sync::mpsc::channel(2);
        let output = Output { frames, needs_keyframe: AtomicBool::new(false) };
        let send = |n, is_keyframe| {
            output.send(EncodedFrame { data: vec![n], captured_at: HostTime(0) }, is_keyframe)
        };
        (1..=3).for_each(|n| send(n, false)); // 3 does not fit
        let mut take = || received.try_recv().ok().map(|frame| frame.data[0]);
        assert_eq!([take(), take(), take()], [Some(1), Some(2), None]);
        send(4, false);
        assert_eq!(take(), None, "4 builds on 3");
        send(5, true);
        send(6, false);
        assert_eq!([take(), take()], [Some(5), Some(6)]);
    }

    #[test]
    fn a_held_encoder_sends_nothing_before_the_next_keyframe() {
        let (frames, mut received) = tokio::sync::mpsc::channel(3);
        let encoder = Encoder::new(frames, 1);
        let output = encoder.state.lock().unwrap().output.clone().unwrap();
        let send = |n, is_keyframe| {
            output.send(EncodedFrame { data: vec![n], captured_at: HostTime(0) }, is_keyframe)
        };
        encoder.hold();
        send(1, false);
        send(2, true);
        send(3, false);
        assert_eq!([(); 3].map(|()| received.try_recv().ok().map(|f| f.data[0])), [Some(2), Some(3), None]);
    }

    #[test]
    fn a_still_picture_is_repeated_a_few_times_and_a_moving_one_never() {
        let (frames, _received) = tokio::sync::mpsc::channel(1);
        let encoder = Encoder::new(frames, 1);
        let mut state = encoder.state.lock().unwrap();
        assert!(!state.takes_repeat(HostTime(100)), "there is nothing to repeat yet");
        (state.last_time, state.repeats) = (Some(HostTime(100)), 2);
        assert!(!state.takes_repeat(HostTime(99)), "it may still be moving");
        assert!(state.takes_repeat(HostTime(100)));
        assert!(state.takes_repeat(HostTime(200)));
        assert!(!state.takes_repeat(HostTime(300)), "and then it is sharp");
    }

    #[test]
    fn splits_length_prefixed_nal_units_and_stops_at_truncation() {
        let avcc = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x41, 0, 0, 0, 9, 0x01];
        let nals: Vec<_> = nal_units(&avcc).collect();
        assert_eq!(nals, [&[0x65, 0xaa][..], &[0x41][..]]);
        assert!(contains_idr(&avcc));
        assert!(!contains_idr(&avcc[6..]));
    }
}
