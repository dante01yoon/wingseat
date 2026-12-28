// The Mac side of bench/ios.mjs: an app without a visible window that gets the host's events and
// says what they did. It behaves as if it filled a 1920x1080 screen. Its text field, menu and
// scroll view are AppKit's own. Copy and paste have a clipboard of
// their own, so the Mac's stays as it is.
//
// Reads "state", "reset", "empty" and "forget" from standard input, and answers with one line of JSON each.

import AppKit

let screen = NSRect(x: 0, y: 0, width: 1920, height: 1080)
let lines = ["The quick brown fox jumps over the lazy dog", "Second line to copy", "Third line", ""]
var log: [[String: Any]] = []
var cursor = NSPoint.zero
var dropped = false
/// Microseconds on the clock that the host stamps its frames with.
func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds / 1000 }

final class App: NSApplication {
    var pressed: NSView?
    /// Events for a process come without a window. This gives them one, also inside AppKit's own
    /// loops for selecting and dragging, which fetch events themselves.
    override func nextEvent(matching mask: NSEvent.EventTypeMask, until: Date?, inMode mode: RunLoop.Mode, dequeue: Bool) -> NSEvent? {
        guard let event = super.nextEvent(matching: mask, until: until, inMode: mode, dequeue: dequeue) else { return nil }
        guard let source = event.cgEvent else { return event }
        switch event.type {
        case .leftMouseDown, .leftMouseUp, .leftMouseDragged, .rightMouseDown, .rightMouseUp, .mouseMoved:
            cursor = NSPoint(x: source.location.x, y: screen.height - source.location.y)
            let button = [.leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp].contains(event.type)
            if dequeue && button {
                log.append(["kind": "\(event.type == .leftMouseDown || event.type == .leftMouseUp ? "left" : "right") \(event.type == .leftMouseDown || event.type == .rightMouseDown ? "down" : "up")",
                            "clicks": event.clickCount, "x": cursor.x, "y": screen.height - cursor.y, "at": now()])
            }
            return NSEvent.mouseEvent(
                with: event.type, location: cursor, modifierFlags: event.modifierFlags, timestamp: event.timestamp,
                windowNumber: wall.windowNumber, context: nil, eventNumber: 0, clickCount: button ? event.clickCount : 0, pressure: 1)
        default: return event
        }
    }

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .keyDown:
            log.append(["kind": "key", "code": event.keyCode, "command": event.modifierFlags.contains(.command)])
            if event.modifierFlags.contains(.command) { _ = text.performKeyEquivalent(with: event) } else { text.keyDown(with: event) }
        // macOS gives a scroll to what is under the cursor, wherever the sender meant.
        case .scrollWheel: wall.contentView!.hitTest(cursor)?.scrollWheel(with: event)
        case .keyUp, .flagsChanged: break
        // A window that was never shown passes no mouse events on.
        case .leftMouseDown:
            pressed = wall.contentView!.hitTest(event.locationInWindow)
            pressed?.mouseDown(with: event)
        case .leftMouseDragged: pressed?.mouseDragged(with: event)
        case .leftMouseUp: pressed?.mouseUp(with: event)
        case .rightMouseDown, .rightMouseUp, .mouseMoved: break
        default: super.sendEvent(event)
        }
    }
}

final class Field: NSTextView {
    var clipboard = ""
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        switch event.keyCode {
        case 8: clipboard = (string as NSString).substring(with: selectedRange())
        case 9: insertText(clipboard, replacementRange: selectedRange())
        case 0: selectAll(nil)
        default: return false
        }
        return true
    }
}

/// A file that can be dragged into a folder.
final class Desk: NSView {
    let file = NSRect(x: 40, y: 40, width: 64, height: 64), folder = NSRect(x: 340, y: 140, width: 64, height: 64)
    var held = false, moves = 0
    override func mouseDown(with event: NSEvent) { held = file.contains(convert(event.locationInWindow, from: nil)); moves = 0 }
    override func mouseDragged(with event: NSEvent) { moves += 1 }
    override func mouseUp(with event: NSEvent) {
        dropped = dropped || (held && moves > 0 && folder.contains(convert(event.locationInWindow, from: nil)))
        held = false
    }
}

let app = App.shared as! App
app.setActivationPolicy(.prohibited)
let wall = NSWindow(contentRect: screen, styleMask: .borderless, backing: .buffered, defer: false)
wall.acceptsMouseMovedEvents = true
let text = Field(frame: NSRect(x: 100, y: 580, width: 800, height: 400))
text.font = .systemFont(ofSize: 15)
for off in [\NSTextView.isAutomaticQuoteSubstitutionEnabled, \.isAutomaticTextReplacementEnabled, \.isAutomaticSpellingCorrectionEnabled, \.isContinuousSpellCheckingEnabled] { text[keyPath: off] = false }
let desk = Desk(frame: NSRect(x: 1000, y: 580, width: 500, height: 300))
let scroller = NSScrollView(frame: NSRect(x: 1000, y: 100, width: 600, height: 400))
let long = NSTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400))
long.string = (1...400).map { "Row \($0)" }.joined(separator: "\n")
scroller.documentView = long
[text, desk, scroller].forEach(wall.contentView!.addSubview)
wall.makeFirstResponder(text)
long.layoutManager!.ensureLayout(for: long.textContainer!)

func reset() {
    text.string = lines.joined(separator: "\n")
    text.setSelectedRange(NSRange(location: 0, length: 0))
    text.clipboard = ""
    (log, dropped) = ([], false)
    long.scroll(NSPoint(x: 0, y: 2000))
}

/// Top-left origin, like the events.
func box(_ view: NSView, _ rect: NSRect) -> [Double] {
    let r = view.convert(rect, to: nil)
    return [r.minX, screen.height - r.maxY, r.width, r.height]
}

func state() -> [String: Any] {
    let length = (text.string as NSString).length
    let letters = (0..<min(length, 200)).map { i -> [Double] in
        let glyphs = text.layoutManager!.glyphRange(forCharacterRange: NSRange(location: i, length: 1), actualCharacterRange: nil)
        let r = text.layoutManager!.boundingRect(forGlyphRange: glyphs, in: text.textContainer!)
        return box(text, r.offsetBy(dx: text.textContainerOrigin.x, dy: text.textContainerOrigin.y))
    }
    let selection = text.selectedRange()
    return ["text": text.string, "selection": [selection.location, selection.length], "letters": letters, "log": log,
            "cursor": [cursor.x, screen.height - cursor.y], "scrolled": long.visibleRect.minY - 2000, "dropped": dropped,
            "clipboard": text.clipboard, "now": now(),
            "places": ["file": box(desk, desk.file), "folder": box(desk, desk.folder), "rows": box(scroller, scroller.bounds),
                       "item": box(desk, NSRect(x: 300, y: 40, width: 160, height: 22)), "blank": box(desk, NSRect(x: 0, y: 240, width: 500, height: 60))]]
}

reset()
Thread.detachNewThread {
    while let line = readLine() {
        DispatchQueue.main.async {
            if line == "forget" { log = [] } else if line != "state" { reset() }
            if line == "empty" { text.string = "" }
            print(String(decoding: try! JSONSerialization.data(withJSONObject: state()), as: UTF8.self))
            fflush(stdout)
        }
    }
    exit(0)
}
app.run()
