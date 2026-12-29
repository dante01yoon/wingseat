//! Choosing a display, over the viewer's own WebSocket. The displays are made up.
#![cfg(debug_assertions)]

#[allow(dead_code, reason = "shared with tests/safety.rs, which uses all of it")]
mod common;

use std::sync::Mutex;

use common::*;
use serde_json::{Value, json};
use wingseat::media::{Display, Source};

fn display(id: u32, origin: (f64, f64), width: f64, height: f64) -> Display {
    Display { id, is_built_in: id == 1, width, height, origin }
}

fn click(picture: Option<u32>, down: bool) -> Value {
    json!({ "type": "input", "picture": picture, "event": {
        "kind": "button", "at": [0.5, 0.5], "button": "left", "down": down, "clicks": 1 } })
}

#[tokio::test]
async fn a_click_goes_to_the_display_that_was_on_the_page_or_nowhere() {
    static DISPLAYS: Mutex<Vec<Display>> = Mutex::new(Vec::new());
    let set = |displays: &[Display]| *DISPLAYS.lock().unwrap() = displays.to_vec();
    let (main, left) = (display(1, (0.0, 0.0), 1512.0, 982.0), display(7, (-1920.0, -100.0), 1920.0, 1080.0));
    set(&[main, left]);
    let recorder = Recorder::default();
    let source = Source::PatternOn(|| DISPLAYS.lock().unwrap().clone());
    let mut host = TestHost::start_with(PATIENT, Some(recorder.clone()), None, source).await;
    let mut viewer = host.pair().await;
    viewer.send(json!({ "type": "take_over" })).await;
    let status = viewer.status(|status| status["has_control"] == true).await;
    assert_eq!(
        status["displays"],
        json!([
            { "id": 1, "is_built_in": true, "width": 1512.0, "height": 982.0 },
            { "id": 7, "is_built_in": false, "width": 1920.0, "height": 1080.0 },
        ])
    );
    viewer.send(click(Some(1), true)).await;
    viewer.settle().await;
    assert!(recorder.take().is_empty(), "there is no picture yet");

    let answer = viewer.show(1, None).await;
    assert_eq!((&answer["picture"], &answer["display"]["id"]), (&json!(1), &json!(1)), "the main one first");
    recorder.take();
    viewer.send(click(Some(1), true)).await;
    assert_eq!(viewer.show(2, Some(7)).await["display"]["id"], 7);
    let seen = recorder.take();
    assert!(seen[0].ends_with("on Some(1)") && seen[1] == "release", "{seen:?}");

    for late in [Some(1), None, Some(3)] {
        viewer.send(click(late, true)).await;
    }
    viewer.settle().await;
    assert!(recorder.take().is_empty(), "meant for another picture");
    viewer.send(click(Some(2), true)).await;
    // A key goes wherever the Mac's own keyboard would.
    let key =
        json!({ "type": "input", "picture": 1, "event": { "kind": "key", "code": "KeyA", "down": true } });
    viewer.send(key).await;
    viewer.settle().await;
    let seen = recorder.take();
    assert!(seen.len() == 2 && seen[0].ends_with("on Some(7)"), "{seen:?}");

    // Unplugged. The page hears of it, and nothing lands on what is left until there is a new picture.
    set(&[main]);
    viewer.send(click(Some(2), true)).await;
    viewer.status(|status| status["displays"].as_array().unwrap().len() == 1).await;
    viewer.send(click(Some(2), true)).await;
    viewer.settle().await;
    assert!(recorder.take().is_empty());
    assert_eq!(viewer.show(3, Some(7)).await["display"]["id"], 1, "the main one instead");
    viewer.send(click(Some(3), true)).await;
    viewer.settle().await;
    assert!(recorder.take().last().unwrap().ends_with("on Some(1)"));
}

#[tokio::test]
async fn approvals_and_stop_go_on_while_displays_and_pictures_come_and_go() {
    static DISPLAYS: Mutex<Vec<Display>> = Mutex::new(Vec::new());
    let source = Source::PatternOn(|| DISPLAYS.lock().unwrap().clone());
    let mut host = TestHost::start_with(PATIENT, None, None, source).await;
    let mut viewer = host.pair().await;
    for (picture, sdp) in [(1, "v=0"), (2, "H264/90000")] {
        let hook = hook(&host.socket, "Bash").await;
        let id = viewer.waiting_ask().await;
        DISPLAYS.lock().unwrap().push(display(picture, (0.0, 0.0), 100.0, 100.0));
        viewer.send(json!({ "type": "offer", "sdp": sdp, "picture": picture, "display": 99 })).await;
        assert_eq!(viewer.until("video_failed").await["picture"], picture);
        viewer.send(json!({ "type": "decide", "id": id, "allow": true })).await;
        assert_allowed(hook).await;
    }
    let waiting = hook(&host.socket, "Bash").await;
    viewer.waiting_ask().await;
    viewer.show(3, Some(2)).await;
    viewer.send(json!({ "type": "stop" })).await;
    assert_blocked(waiting, "stopped this session").await;
}
