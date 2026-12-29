//! ScreenCaptureKit capture of a display, or of one window for the demo.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_graphics::CGMainDisplayID;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::*;

use super::encoder::Encoder;
use super::{DisplayId, HostTime};
use crate::awake::Awake;

const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// H.264 tops out near 4096x2304, so 5K and 6K displays are scaled down.
const MAX_LONG_EDGE: f64 = 3840.0;

pub enum Subject {
    /// `None` is the main one.
    Display(Option<DisplayId>),
    /// Only the window of this process.
    #[cfg(debug_assertions)]
    WindowOf(i32),
}

pub struct Capture {
    stream: Retained<SCStream>,
    _output: Retained<FrameOutput>,
    /// ScreenCaptureKit sends no frames while the display is off, and the last one would stand still.
    _awake: Awake,
}

// SAFETY: SCStream is documented as usable from any thread; we only start and stop it.
unsafe impl Send for Capture {}

impl Capture {
    pub fn start(encoder: Arc<Encoder>, subject: Subject) -> Result<Self> {
        let shows_cursor = matches!(subject, Subject::Display(_));
        let from_new_process = match subject {
            Subject::Display(id) => super::display::scale_if_new(id.unwrap_or_else(CGMainDisplayID)),
            #[cfg(debug_assertions)]
            Subject::WindowOf(_) => None,
        };
        let filter = filter(subject)?;
        let scale = from_new_process.unwrap_or_else(|| f64::from(unsafe { filter.pointPixelScale() }));
        let queue = DispatchQueue::new("wingseat.capture", None);
        let output = FrameOutput::new(encoder);
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &configuration(&filter, scale, shows_cursor),
                Some(ProtocolObject::from_ref(&*output)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| anyhow!("{}", e.localizedDescription()))?;
            stream
        };

        let (tx, rx) = mpsc::channel();
        let started = RcBlock::new(move |error: *mut NSError| {
            let _ = tx.send(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&started)) };
        match rx.recv_timeout(REPLY_TIMEOUT).context("ScreenCaptureKit did not start")? {
            None => Ok(Self { stream, _output: output, _awake: Awake::display() }),
            Some(error) => Err(anyhow!("screen capture refused: {error}")),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) }
    }
}

fn filter(subject: Subject) -> Result<Retained<SCContentFilter>> {
    let (tx, rx) = mpsc::channel();
    let reply = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let filter = unsafe { content.as_ref() }.and_then(|content| match subject {
            Subject::Display(id) => display(content, id.unwrap_or_else(CGMainDisplayID)),
            #[cfg(debug_assertions)]
            Subject::WindowOf(process) => window(content, process),
        });
        let error = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
        let _ = tx.send(SendFilter(filter.ok_or(error)));
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&reply) };
    let SendFilter(filter) = rx.recv_timeout(REPLY_TIMEOUT).context("ScreenCaptureKit did not answer")?;
    filter.map_err(|error| {
        let error = error.unwrap_or_else(|| "it was not found".into());
        anyhow!("cannot capture the screen: {error}. Allow it under System Settings > Privacy & Security > Screen Recording")
    })
}

fn display(content: &SCShareableContent, id: DisplayId) -> Option<Retained<SCContentFilter>> {
    let display = unsafe { content.displays() }.iter().find(|d| unsafe { d.displayID() } == id)?;
    Some(unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new())
    })
}

/// Nothing but this window gets into the picture, wherever it is.
#[cfg(debug_assertions)]
fn window(content: &SCShareableContent, process: i32) -> Option<Retained<SCContentFilter>> {
    let is_its = |w: &SCWindow| {
        unsafe { w.owningApplication() }.is_some_and(|app| unsafe { app.processID() } == process)
    };
    // Connects to the window server. The filter for a window ends the process without that.
    CGMainDisplayID();
    let window = unsafe { content.windows() }.iter().find(|w| is_its(w))?;
    Some(unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) })
}

struct SendFilter(Result<Retained<SCContentFilter>, Option<String>>);
// SAFETY: SCContentFilter is a description of what to capture that nobody changes.
unsafe impl Send for SendFilter {}

unsafe fn configuration(
    filter: &SCContentFilter,
    scale: f64,
    shows_cursor: bool,
) -> Retained<SCStreamConfiguration> {
    unsafe {
        let points = filter.contentRect().size;
        let (width, height) = (points.width * scale, points.height * scale);
        let shrink = (MAX_LONG_EDGE / width.max(height)).min(1.0);
        let even = |pixels: f64| (pixels * shrink / 2.0).round() as usize * 2;

        let config = SCStreamConfiguration::new();
        config.setWidth(even(width));
        config.setHeight(even(height));
        config.setMinimumFrameInterval(CMTime::new(1, 60));
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setShowsCursor(shows_cursor);
        // The encoder keeps the last frame for refreshes, so leave the pool some room.
        config.setQueueDepth(5);
        config
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and FrameOutput does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Encoder>]
    struct FrameOutput;

    unsafe impl NSObjectProtocol for FrameOutput {}

    unsafe impl SCStreamOutput for FrameOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _: &SCStream, sample: &CMSampleBuffer, _: SCStreamOutputType) {
            // Samples without an image only report that the screen is idle.
            let Some(image) = (unsafe { sample.image_buffer() }) else { return };
            // The timestamp is when the Mac's own display shows the frame, often a few ms from now.
            // Never count from later than the moment we had the picture.
            let shown_at = HostTime::from(unsafe { sample.presentation_time_stamp() });
            let captured_at = shown_at.min(HostTime::now());
            if let Err(error) = self.ivars().encode(&image, captured_at) {
                eprintln!("{error:#}");
            }
        }
    }

    unsafe impl SCStreamDelegate for FrameOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _: &SCStream, error: &NSError) {
            eprintln!("screen capture stopped: {}", error.localizedDescription());
            self.ivars().finish();
        }
    }
);

impl FrameOutput {
    fn new(encoder: Arc<Encoder>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(encoder);
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// What macOS says this process holds, apart from what other tests hold meanwhile.
    fn keeps_the_display_on(wanted: bool) -> bool {
        let owner = format!("pid {}(", std::process::id());
        (0..50).any(|_| {
            let output = Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
            let is_held = String::from_utf8_lossy(&output.stdout).lines().any(|line| {
                line.trim_start().starts_with(&owner) && line.contains(" PreventUserIdleDisplaySleep ")
            });
            std::thread::sleep(Duration::from_millis(100));
            is_held == wanted
        })
    }

    #[test]
    #[ignore = "needs Screen Recording and a display that is on"]
    fn the_display_stays_on_exactly_while_the_screen_is_captured() {
        let (frames, _received) = tokio::sync::mpsc::channel(1);
        assert!(keeps_the_display_on(false));
        let capture =
            Capture::start(Arc::new(Encoder::new(frames, 12_000_000)), Subject::Display(None)).unwrap();
        assert!(keeps_the_display_on(true));
        drop(capture);
        assert!(keeps_the_display_on(false));
    }
}
