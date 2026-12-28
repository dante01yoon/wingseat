//! Mouse, scroll and keyboard from the browser, as Quartz events.

use std::collections::BTreeSet;

use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::*;
use serde::Deserialize;

use crate::keys;
use crate::media::Display;

/// Where input goes. The tests use a recorder, so they never touch the real mouse.
pub trait InputSink: Send {
    /// `on` is the display that a position is on. Without one, an event that needs it does nothing. Long
    /// text is dropped from the keystroke on at which `is_allowed` says no.
    fn send(&mut self, event: InputEvent, on: Option<Display>, is_allowed: &dyn Fn() -> bool);
    /// Lets go of everything still held down, so a dropped connection cannot leave a key stuck.
    fn release_all(&mut self);
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputEvent {
    Move {
        at: ScreenPoint,
    },
    /// `clicks` is 1 for a single click, 2 for a double click, and so on.
    Button {
        at: ScreenPoint,
        button: Button,
        down: bool,
        clicks: u8,
    },
    Scroll {
        at: ScreenPoint,
        dx: i32,
        dy: i32,
    },
    /// `code` is the DOM `KeyboardEvent.code`: a physical key, so the Mac's own layout and input
    /// method decide what it types.
    Key {
        code: String,
        down: bool,
    },
    /// Finished text from an on-screen keyboard, which has no physical keys.
    Text {
        text: String,
    },
}

impl InputEvent {
    pub(crate) fn at(&self) -> Option<ScreenPoint> {
        match self {
            Self::Move { at } | Self::Button { at, .. } | Self::Scroll { at, .. } => Some(*at),
            Self::Key { .. } | Self::Text { .. } => None,
        }
    }
}

/// A position on the captured display, as a fraction of its width and height.
///
/// Fractions need no knowledge of pixels, points or the size of the video, so Retina displays,
/// scaled captures and zoomed pages all come out right.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "(f64, f64)")]
pub struct ScreenPoint {
    x: f64,
    y: f64,
}

impl TryFrom<(f64, f64)> for ScreenPoint {
    type Error = &'static str;

    fn try_from((x, y): (f64, f64)) -> Result<Self, Self::Error> {
        let on_screen = 0.0..=1.0;
        if on_screen.contains(&x) && on_screen.contains(&y) {
            Ok(Self { x, y })
        } else {
            Err("position outside the screen")
        }
    }
}

impl ScreenPoint {
    /// To global points. The far edge belongs to the last point of this display, not to the next.
    fn on(self, display: Display) -> CGPoint {
        let along = |origin: f64, length: f64, fraction: f64| origin + (fraction * length).min(length - 1.0);
        CGPoint::new(
            along(display.origin.0, display.width, self.x),
            along(display.origin.1, display.height, self.y),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    fn quartz(self) -> (CGMouseButton, [CGEventType; 3]) {
        use CGEventType as T;
        match self {
            Self::Left => (CGMouseButton::Left, [T::LeftMouseDown, T::LeftMouseUp, T::LeftMouseDragged]),
            Self::Right => (CGMouseButton::Right, [T::RightMouseDown, T::RightMouseUp, T::RightMouseDragged]),
            Self::Middle => {
                (CGMouseButton::Center, [T::OtherMouseDown, T::OtherMouseUp, T::OtherMouseDragged])
            }
        }
    }
}

/// Changes with every pointer, button, scroll and key event from the Mac's own hardware. Needs no permission. Programs that
/// post events where the hardware does also count.
pub fn uses_of_this_mac() -> u32 {
    use CGEventType as T;
    let types = [
        T::MouseMoved,
        T::LeftMouseDown,
        T::LeftMouseUp,
        T::LeftMouseDragged,
        T::RightMouseDown,
        T::RightMouseUp,
        T::RightMouseDragged,
        T::OtherMouseDown,
        T::OtherMouseUp,
        T::OtherMouseDragged,
        T::ScrollWheel,
        T::KeyDown,
        T::KeyUp,
        T::FlagsChanged,
    ];
    let count = |kind| CGEventSource::counter_for_event_type(CGEventSourceStateID::HIDSystemState, kind);
    types.into_iter().map(count).fold(0, u32::wrapping_add)
}

const RETURN: u16 = 36;
/// One event carries at most this many UTF-16 units.
const TEXT_PER_EVENT: usize = 20;

/// Turns viewer input into Quartz events. Posting them needs the Accessibility permission.
pub struct Injector {
    post: Box<dyn FnMut(&CGEvent) + Send>,
    buttons: BTreeSet<Button>,
    keys: BTreeSet<u16>,
    at: CGPoint,
    /// Where the last mouse event has put the cursor.
    cursor: CGPoint,
}

impl Injector {
    /// Posts to the whole session, as if from the Mac's own mouse and keyboard.
    pub fn system() -> Self {
        Self::new(|event| CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event)))
    }

    /// The same, one step later, where [`uses_of_this_mac`] does not count it.
    pub fn uncounted() -> Self {
        Self::new(|event| CGEvent::post(CGEventTapLocation::SessionEventTap, Some(event)))
    }

    /// Posts to one process only. For `bench/ios.mjs`, so that a test does not take the mouse from
    /// whoever works on this Mac. Not in a release build.
    #[cfg(debug_assertions)]
    pub fn only_to(process: i32) -> Self {
        Self::new(move |event| CGEvent::post_to_pid(process, Some(event)))
    }

    pub(crate) fn new(post: impl FnMut(&CGEvent) + Send + 'static) -> Self {
        let at = CGPoint::ZERO;
        Self { post: Box::new(post), buttons: BTreeSet::new(), keys: BTreeSet::new(), at, cursor: at }
    }

    pub fn is_permitted() -> bool {
        CGPreflightPostEventAccess()
    }

    fn mouse(&mut self, kind: CGEventType, button: CGMouseButton, clicks: u8) {
        let event = CGEvent::new_mouse_event(None, kind, self.at, button);
        CGEvent::set_integer_value_field(event.as_deref(), CGEventField::MouseEventClickState, clicks.into());
        self.post(event);
        self.cursor = self.at;
    }

    fn moved(&mut self) {
        let (code, kind) = match self.buttons.first() {
            Some(held) => {
                let (code, [.., dragged]) = held.quartz();
                (code, dragged)
            }
            None => (CGMouseButton::Left, CGEventType::MouseMoved),
        };
        self.mouse(kind, code, 1);
    }

    fn button(&mut self, button: Button, down: bool, clicks: u8) {
        let (code, [pressed, released, _]) = button.quartz();
        if down {
            self.buttons.insert(button);
        } else if !self.buttons.remove(&button) {
            return;
        }
        self.mouse(if down { pressed } else { released }, code, clicks);
    }

    fn key(&mut self, key: u16, down: bool) {
        if down {
            self.keys.insert(key);
        } else if !self.keys.remove(&key) {
            return;
        }
        self.post(CGEvent::new_keyboard_event(None, key, down));
    }

    /// Types text as it is, whatever layout or input method the Mac uses.
    fn text(&mut self, text: &str, is_allowed: &dyn Fn() -> bool) {
        for (index, line) in text.replace("\r\n", "\n").split(['\n', '\r']).enumerate() {
            if index > 0 {
                if !is_allowed() {
                    return;
                }
                self.key(RETURN, true);
                self.key(RETURN, false);
            }
            let mut piece = Vec::new();
            for character in line.chars() {
                if piece.len() + character.len_utf16() > TEXT_PER_EVENT {
                    if !is_allowed() {
                        return;
                    }
                    self.type_piece(&std::mem::take(&mut piece));
                }
                piece.extend_from_slice(character.encode_utf16(&mut [0; 2]));
            }
            if !piece.is_empty() {
                if !is_allowed() {
                    return;
                }
                self.type_piece(&piece);
            }
        }
    }

    fn type_piece(&mut self, units: &[u16]) {
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(None, 0, down);
            // SAFETY: the pointer and the length describe `units`, which the call only reads.
            unsafe {
                CGEvent::keyboard_set_unicode_string(event.as_deref(), units.len() as _, units.as_ptr());
            }
            self.post(event);
        }
    }

    /// Modifiers are stated on every event, so a Shift held on the Mac's own keyboard does not mix
    /// with what the viewer sends.
    fn post(&mut self, event: Option<CFRetained<CGEvent>>) {
        let Some(event) = event else { return };
        let flags = self.keys.iter().fold(CGEventFlags(0), |flags, key| flags | keys::modifier(*key));
        CGEvent::set_flags(Some(&event), flags);
        (self.post)(&event);
    }
}

impl InputSink for Injector {
    fn send(&mut self, event: InputEvent, on: Option<Display>, is_allowed: &dyn Fn() -> bool) {
        if let Some(at) = event.at() {
            let Some(display) = on else { return };
            self.at = at.on(display);
        }
        match event {
            InputEvent::Move { .. } => self.moved(),
            InputEvent::Button { button, down, clicks, .. } => self.button(button, down, clicks),
            InputEvent::Scroll { dx, dy, .. } => {
                // macOS scrolls what is under the cursor. A finger can scroll without having moved it.
                if self.at != self.cursor {
                    self.moved();
                }
                // Browsers count down and right as positive, Quartz the opposite.
                let (up, left) = (dy.saturating_neg(), dx.saturating_neg());
                self.post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, up, left, 0));
            }
            InputEvent::Key { code, down } => {
                if let Some(key) = keys::virtual_key(&code) {
                    self.key(key, down);
                }
            }
            InputEvent::Text { text } => self.text(&text, is_allowed),
        }
    }

    fn release_all(&mut self) {
        for button in self.buttons.clone() {
            self.button(button, false, 1);
        }
        for key in self.keys.clone() {
            self.key(key, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f64, y: f64, width: f64, height: f64) -> Display {
        Display { id: 1, is_built_in: false, width, height, origin: (x, y) }
    }

    fn macbook() -> Option<Display> {
        Some(display(0.0, 0.0, 1512.0, 982.0))
    }

    fn at(x: f64, y: f64) -> ScreenPoint {
        ScreenPoint::try_from((x, y)).unwrap()
    }

    #[test]
    fn fractions_land_on_points_not_pixels() {
        // A 14" MacBook Pro: 3024x1964 pixels, 1512x982 points. Events are in points.
        let retina = display(0.0, 0.0, 1512.0, 982.0);
        assert_eq!(at(0.5, 0.5).on(retina), CGPoint::new(756.0, 491.0));
    }

    #[test]
    fn corners_stay_on_a_display_that_is_not_at_the_origin() {
        let second = display(-1920.0, 100.0, 1920.0, 1080.0);
        assert_eq!(at(0.0, 0.0).on(second), CGPoint::new(-1920.0, 100.0));
        assert_eq!(at(1.0, 1.0).on(second), CGPoint::new(-1.0, 1179.0));
        let above = display(200.0, -1440.0, 2560.0, 1440.0);
        assert_eq!(at(0.0, 0.0).on(above), CGPoint::new(200.0, -1440.0));
        assert_eq!(at(1.0, 1.0).on(above), CGPoint::new(2759.0, -1.0));
    }

    /// The events a script of viewer messages produces. Nothing is posted.
    fn events(script: &[&str]) -> Vec<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let record = move |event: &CGEvent| {
            let event = Some(event);
            let at = CGEvent::location(event);
            let field = |field| CGEvent::integer_value_field(event, field);
            let detail = match CGEvent::r#type(event) {
                CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged => {
                    let shift = CGEvent::flags(event).contains(CGEventFlags::MaskShift);
                    let (mut length, mut units) = (0, [0u16; 32]);
                    unsafe {
                        CGEvent::keyboard_get_unicode_string(event, 32, &mut length, units.as_mut_ptr())
                    };
                    let text = String::from_utf16_lossy(&units[..length as usize]);
                    match field(CGEventField::KeyboardEventKeycode) {
                        0 => format!("text={text}"),
                        key => format!("key={key} shift={shift}"),
                    }
                }
                CGEventType::ScrollWheel => format!(
                    "up={} left={}",
                    field(CGEventField::ScrollWheelEventPointDeltaAxis1),
                    field(CGEventField::ScrollWheelEventPointDeltaAxis2)
                ),
                _ => format!("{},{} clicks={}", at.x, at.y, field(CGEventField::MouseEventClickState)),
            };
            tx.send(format!("{} {detail}", CGEvent::r#type(event).0)).unwrap();
        };
        let mut injector = Injector::new(record);
        for message in script {
            injector.send(serde_json::from_str(message).unwrap(), macbook(), &|| true);
        }
        injector.release_all();
        drop(injector);
        rx.iter().collect()
    }

    // CGEventType numbers: 1 left down, 2 left up, 5 moved, 6 left dragged, 10 key down, 11 key up,
    // 12 flags changed, 22 scroll.
    #[test]
    fn a_held_button_turns_moves_into_drags_and_is_let_go_at_the_end() {
        let got = events(&[
            r#"{"kind":"move","at":[0.25,0.5]}"#,
            r#"{"kind":"button","at":[0.25,0.5],"button":"left","down":true,"clicks":2}"#,
            r#"{"kind":"move","at":[0.5,0.5]}"#,
        ]);
        assert_eq!(
            got,
            ["5 378,491 clicks=1", "1 378,491 clicks=2", "6 756,491 clicks=1", "2 756,491 clicks=1"]
        );
    }

    #[test]
    fn held_modifiers_mark_later_keys_and_are_let_go_at_the_end() {
        let got = events(&[
            r#"{"kind":"key","code":"ShiftLeft","down":true}"#,
            r#"{"kind":"key","code":"Digit1","down":true}"#,
            r#"{"kind":"key","code":"Digit1","down":false}"#,
            r#"{"kind":"key","code":"KeyQ","down":false}"#,
            r#"{"kind":"key","code":"NoSuchKey","down":true}"#,
        ]);
        let keys: Vec<_> = got.iter().map(|event| event.split_once(' ').unwrap().1).collect();
        assert_eq!(
            keys,
            ["key=56 shift=true", "key=18 shift=true", "key=18 shift=true", "key=56 shift=false"]
        );
    }

    #[test]
    fn text_is_typed_whole_and_line_breaks_are_the_return_key() {
        let typed = |text: &str| {
            let message = serde_json::json!({ "kind": "text", "text": text }).to_string();
            let got = events(&[&message]);
            got.into_iter().filter(|event| event.starts_with("10 ")).collect::<Vec<_>>()
        };
        assert_eq!(typed("안녕, 👋"), ["10 text=안녕, 👋"]);
        assert_eq!(typed("a\r\nb"), ["10 text=a", "10 key=36 shift=false", "10 text=b"]);
        let nineteen = "x".repeat(19);
        assert_eq!(typed(&format!("{nineteen}👋")), [format!("10 text={nineteen}"), "10 text=👋".into()]);
    }

    #[test]
    fn text_stops_at_the_keystroke_that_is_not_allowed() {
        // Two pieces, Return, a piece, Return, a piece. Each is a press and a release.
        let text = format!("{}\nb\nc", "a".repeat(30));
        for allowed in 0..8usize {
            let (tx, posted) = std::sync::mpsc::channel();
            let mut injector = Injector::new(move |_| tx.send(()).unwrap());
            let left = std::cell::Cell::new(allowed);
            let is_allowed = || left.replace(left.get().saturating_sub(1)) > 0;
            injector.send(InputEvent::Text { text: text.clone() }, None, &is_allowed);
            assert_eq!(posted.try_iter().count(), 2 * allowed.min(6));
        }
    }

    /// A measurement, not a check. This process is the target, and it reads no events.
    /// Run: cargo test --release --lib longest_paste -- --ignored --nocapture
    #[test]
    #[ignore = "posts real events, to this process only"]
    fn longest_paste() {
        let posts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = posts.clone();
        let this = std::process::id() as i32;
        let to_this = move |event: &CGEvent| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            CGEvent::post_to_pid(this, Some(event));
        };
        let mut injector = Injector::new(to_this);
        // In JSON a line break takes two bytes, so three bytes of a message make four events.
        for (name, text) in [("one line", "x".repeat(65_000)), ("short lines", "x\n".repeat(21_800))] {
            posts.store(0, std::sync::atomic::Ordering::Relaxed);
            let start = std::time::Instant::now();
            injector.send(InputEvent::Text { text }, None, &|| true);
            println!("{name}: {posts:?} events in {:?}", start.elapsed());
        }
    }

    #[test]
    fn scrolling_down_in_the_browser_scrolls_down_on_the_mac() {
        assert_eq!(events(&[r#"{"kind":"scroll","at":[0,0],"dx":0,"dy":30}"#]), ["22 up=-30 left=0"]);
    }

    #[test]
    fn a_scroll_takes_the_cursor_to_its_place_first() {
        let scroll = r#"{"kind":"scroll","at":[0.25,0.5],"dx":0,"dy":30}"#;
        assert_eq!(events(&[scroll, scroll]), ["5 378,491 clicks=1", "22 up=-30 left=0", "22 up=-30 left=0"]);
    }

    #[test]
    fn positions_outside_the_screen_do_not_parse() {
        let parse = |at| serde_json::from_str::<InputEvent>(&format!(r#"{{"kind":"move","at":{at}}}"#));
        assert!(parse("[0.25,1]").is_ok());
        for bad in ["[1.01,0]", "[-0.1,0]", "[null,0]", "[0]", "[1e999,0]"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
