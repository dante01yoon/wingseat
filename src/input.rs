//! Mouse, scroll and keyboard from the browser, as Quartz events.

use std::collections::BTreeSet;

use objc2_core_foundation::{CFRetained, CGPoint, CGRect};
use objc2_core_graphics::*;
use serde::Deserialize;

use crate::keys;
use crate::media::main_display_bounds;

/// Where input goes. The tests use a recorder, so they never touch the real mouse.
pub trait InputSink: Send {
    fn send(&mut self, event: InputEvent);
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
    fn on(self, display: CGRect) -> CGPoint {
        let along = |origin: f64, length: f64, fraction: f64| origin + (fraction * length).min(length - 1.0);
        CGPoint::new(
            along(display.origin.x, display.size.width, self.x),
            along(display.origin.y, display.size.height, self.y),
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

/// Posts events to the whole session. Needs the Accessibility permission.
#[derive(Default)]
pub struct Injector {
    buttons: BTreeSet<Button>,
    keys: BTreeSet<u16>,
    at: CGPoint,
}

impl Injector {
    pub fn is_permitted() -> bool {
        CGPreflightPostEventAccess()
    }

    fn mouse(&mut self, kind: CGEventType, button: CGMouseButton, clicks: u8) {
        let event = CGEvent::new_mouse_event(None, kind, self.at, button);
        CGEvent::set_integer_value_field(event.as_deref(), CGEventField::MouseEventClickState, clicks.into());
        self.post(event);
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

    /// Modifiers are stated on every event, so a Shift held on the Mac's own keyboard does not mix
    /// with what the viewer sends.
    fn post(&self, event: Option<CFRetained<CGEvent>>) {
        let flags = self.keys.iter().fold(CGEventFlags(0), |flags, key| flags | keys::modifier(*key));
        CGEvent::set_flags(event.as_deref(), flags);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
    }
}

impl InputSink for Injector {
    fn send(&mut self, event: InputEvent) {
        if let InputEvent::Move { at } | InputEvent::Button { at, .. } | InputEvent::Scroll { at, .. } = event
        {
            self.at = at.on(main_display_bounds());
        }
        match event {
            InputEvent::Move { .. } => {
                let (code, kind) = match self.buttons.first() {
                    Some(held) => {
                        let (code, [.., dragged]) = held.quartz();
                        (code, dragged)
                    }
                    None => (CGMouseButton::Left, CGEventType::MouseMoved),
                };
                self.mouse(kind, code, 1);
            }
            InputEvent::Button { button, down, clicks, .. } => self.button(button, down, clicks),
            InputEvent::Scroll { dx, dy, .. } => {
                // Browsers count down and right as positive, Quartz the opposite.
                let (up, left) = (dy.saturating_neg(), dx.saturating_neg());
                self.post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, up, left, 0));
            }
            InputEvent::Key { code, down } => {
                if let Some(key) = keys::virtual_key(&code) {
                    self.key(key, down);
                }
            }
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
    use objc2_core_foundation::CGSize;

    fn display(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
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
