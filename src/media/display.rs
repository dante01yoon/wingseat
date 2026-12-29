//! Which displays this Mac has, and where they are.

use std::process::Command;

use objc2_core_foundation::CGRect;
use objc2_core_graphics::*;
use serde::Serialize;

/// macOS's number for a display. It stays the same while the display is connected.
pub type DisplayId = CGDirectDisplayID;

const MAX_DISPLAYS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Display {
    pub id: DisplayId,
    pub is_built_in: bool,
    /// In points.
    pub width: f64,
    pub height: f64,
    /// The top left corner in global points, the space mouse events use. Negative to the left of the main
    /// display or above it.
    #[serde(skip)]
    pub origin: (f64, f64),
}

impl Display {
    fn of(id: DisplayId) -> Self {
        let CGRect { origin, size } = CGDisplayBounds(id);
        Self {
            id,
            is_built_in: CGDisplayIsBuiltin(id),
            width: size.width,
            height: size.height,
            origin: (origin.x, origin.y),
        }
    }

    /// The display that has the menu bar.
    pub(super) fn main() -> Self {
        Self::of(CGMainDisplayID())
    }

    /// Where it is now, going by a new list. `None` once it is gone or has another size: a position on the
    /// picture that was taken before would then be somewhere else.
    pub(super) fn place_in(&self, now: &[Self]) -> Option<Self> {
        let is_same = |now: &&Self| (now.id, now.width, now.height) == (self.id, self.width, self.height);
        now.iter().find(is_same).copied()
    }
}

/// Pixels for each point. `None` if macOS does not tell this process.
pub fn scale(id: DisplayId) -> Option<f64> {
    let mode = CGDisplayCopyDisplayMode(id);
    let points = CGDisplayMode::width(mode.as_deref());
    (points > 0).then(|| CGDisplayMode::pixel_width(mode.as_deref()) as f64 / points as f64)
}

/// macOS has no mode for a display that was connected after this process first looked, and ScreenCaptureKit
/// then takes it for one that is not Retina. A new process is told, so this asks one. `None` if there is no
/// need to, or no answer.
pub(super) fn scale_if_new(id: DisplayId) -> Option<f64> {
    if scale(id).is_some() {
        return None;
    }
    let output =
        Command::new(std::env::current_exe().ok()?).args(["display-scale", &id.to_string()]).output().ok()?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

/// The displays with a picture of their own, the main one first. One that sleeps is still there: the
/// viewer's input is what wakes it.
pub(super) fn displays() -> Vec<Display> {
    let (mut ids, mut count) = ([0; MAX_DISPLAYS], 0);
    // SAFETY: there is room for as many as we say, and both outlive the call.
    let result = unsafe { CGGetOnlineDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &mut count) };
    if result != CGError::Success {
        return Vec::new();
    }
    let is_mirror = |id: &DisplayId| CGDisplayMirrorsDisplay(*id) != kCGNullDirectDisplay;
    let mut displays: Vec<_> =
        ids.into_iter().take(count as usize).filter(|id| !is_mirror(id)).map(Display::of).collect();
    let main = CGMainDisplayID();
    displays.sort_by_key(|display| display.id != main);
    displays
}
