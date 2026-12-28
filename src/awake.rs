//! Keeps the Mac from falling asleep by itself. macOS forgets the request when the process that made it
//! ends, however that happens.

use objc2_core_foundation::CFString;
use objc2_io_kit::{
    IOPMAssertionCreateWithName, IOPMAssertionID, IOPMAssertionRelease, kIOPMAssertionLevelOn,
    kIOReturnSuccess,
};

/// In force until it is dropped. `None` if macOS refused, which leaves the Mac to its own settings.
pub struct Awake(Option<IOPMAssertionID>);

impl Awake {
    /// The display may turn off.
    pub fn system() -> Self {
        Self::hold("PreventUserIdleSystemSleep", "Wingseat: an agent is connected")
    }

    /// The system stays awake with it.
    pub fn display() -> Self {
        Self::hold("PreventUserIdleDisplaySleep", "Wingseat: someone is watching the screen")
    }

    fn hold(kind: &'static str, why: &'static str) -> Self {
        let mut id = 0;
        // SAFETY: both strings are there, and `id` outlives the call.
        let result = unsafe {
            IOPMAssertionCreateWithName(
                Some(&CFString::from_static_str(kind)),
                kIOPMAssertionLevelOn,
                Some(&CFString::from_static_str(why)),
                &mut id,
            )
        };
        if result != kIOReturnSuccess {
            eprintln!("wingseat: macOS does not let us keep this Mac awake (error {result:#x})");
        }
        Self((result == kIOReturnSuccess).then_some(id))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            IOPMAssertionRelease(id);
        }
    }
}
