//! Screen to browser: capture, hardware encode, WebRTC.

mod capture;
mod encoder;
mod network;
mod pattern;
mod session;

pub use capture::main_display_bounds;
pub use session::Session;

use objc2_core_media::{CMClock, CMTime};

/// Microseconds on the Mac's monotonic host clock, the clock ScreenCaptureKit stamps frames with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HostTime(pub u64);

impl HostTime {
    pub fn now() -> Self {
        Self::from(unsafe { CMClock::host_time_clock().time() })
    }

    fn to_cm(self) -> CMTime {
        unsafe { CMTime::new(self.0 as i64, 1_000_000) }
    }
}

impl From<CMTime> for HostTime {
    fn from(time: CMTime) -> Self {
        Self((unsafe { time.seconds() } * 1e6) as u64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The main display. Needs the Screen Recording permission.
    Screen,
    /// A synthetic 1080p60 picture with a machine-readable timecode. Needs no permission and
    /// contains nothing private, so tests and measurements use it.
    TestPattern,
    /// The same with grainy video in it, which takes all the bitrate it can get, and this long from
    /// frame to frame. For `bench/link.mjs`. Not in a release build.
    #[cfg(debug_assertions)]
    BusyPattern(std::time::Duration),
    /// The window of one process, for filming the demo. Not in a release build.
    #[cfg(debug_assertions)]
    WindowOf(i32),
}

/// One access unit in Annex B form.
struct EncodedFrame {
    data: Vec<u8>,
    captured_at: HostTime,
}
