// The Mac window in the demo: an invented café's web page in an editor. It lies outside every
// display, so nobody at this Mac sees it, and it is never the active app. The host captures this
// window alone and sends its events to this process alone.
//
//   cafe FOLDER     lists the real FOLDER, so a command that deletes something shows
//
// Reads "state", "film PATH" and "cut" from standard input, and answers with one line of JSON.

import AppKit

let size = NSSize(width: 1920, height: 1080)
let folder = CommandLine.arguments[1]
func gray(_ white: CGFloat) -> NSColor { NSColor(white: white, alpha: 1) }
func rgb(_ hex: Int) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: 1)
}

var headline = "Good morning", isEvening = false, isEditing = false, isAllSelected = false
var cursor: NSPoint?
/// What the list shows, and since when a name has been missing on the disk.
var names: [String] = [], gone: [String: Date] = [:]
let title = NSRect(x: 600, y: 300, width: 720, height: 120)
let button = NSRect(x: 790, y: 560, width: 340, height: 84)

func isFolder(_ name: String) -> Bool { !name.contains(".") }
func look() {
    let now = ((try? FileManager.default.contentsOfDirectory(atPath: folder)) ?? []).filter { !$0.hasPrefix(".") }
    for name in names where !now.contains(name) && gone[name] == nil { gone[name] = Date() }
    for (name, since) in gone where now.contains(name) || since.timeIntervalSinceNow < -2.5 {
        gone[name] = nil
        names.removeAll { $0 == name }
    }
    names = Array(Set(names + now)).sorted { (isFolder($1) ? 1 : 0, $0) < (isFolder($0) ? 1 : 0, $1) }
}

final class Page: NSView {
    override var isFlipped: Bool { true }

    func fill(_ rect: NSRect, _ color: NSColor, radius: CGFloat = 0) {
        color.setFill()
        NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
    }
    @discardableResult
    func text(_ string: String, _ font: NSFont, _ color: NSColor, x: CGFloat, y: CGFloat, centred: Bool = false, struck: Bool = false) -> NSRect {
        let drawn = NSAttributedString(string: string, attributes: [
            .font: font, .foregroundColor: color, .strikethroughStyle: struck ? 2 : 0])
        let box = drawn.size()
        let at = NSPoint(x: centred ? x - box.width / 2 : x, y: y)
        drawn.draw(at: at)
        return NSRect(origin: at, size: box)
    }
    func symbol(_ name: String, _ color: NSColor, _ points: CGFloat, x: CGFloat, y: CGFloat) {
        let look = NSImage.SymbolConfiguration(pointSize: points, weight: .regular).applying(.init(paletteColors: [color]))
        let image = NSImage(systemSymbolName: name, accessibilityDescription: nil)!.withSymbolConfiguration(look)!
        image.draw(in: NSRect(origin: NSPoint(x: x, y: y), size: image.size), from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    }

    override func draw(_ dirty: NSRect) {
        fill(bounds, rgb(0xf6f5f2))
        drawFiles()
        drawCode()
        drawCafe()
        fill(NSRect(x: 0, y: 0, width: 1920, height: 70), rgb(0xe7e5e0))
        for (i, color) in [0xff5f57, 0xfebc2e, 0x28c840].enumerated() {
            fill(NSRect(x: 28 + CGFloat(i) * 38, y: 24, width: 22, height: 22), rgb(color), radius: 11)
        }
        text("tidewater-cafe", .systemFont(ofSize: 30, weight: .semibold), gray(0.25), x: 960, y: 16, centred: true)
    }

    func drawFiles() {
        fill(NSRect(x: 0, y: 70, width: 400, height: 1010), rgb(0xecebe6))
        text("FILES", .systemFont(ofSize: 24, weight: .bold), gray(0.5), x: 36, y: 104)
        for (i, name) in names.enumerated() {
            let y = 160 + CGFloat(i) * 72
            let isGone = gone[name] != nil
            if isGone { fill(NSRect(x: 16, y: y - 8, width: 368, height: 64), rgb(0xd9534f).withAlphaComponent(0.18), radius: 12) }
            let color = isGone ? rgb(0xb8322e) : gray(0.15)
            symbol(isFolder(name) ? "folder.fill" : "doc.text", isGone ? color : isFolder(name) ? rgb(0x4d8fd6) : gray(0.45), 32, x: 34, y: y + 4)
            text(name, .systemFont(ofSize: 38, weight: .medium), color, x: 96, y: y, struck: isGone)
        }
    }

    func drawCode() {
        fill(NSRect(x: 1520, y: 70, width: 400, height: 1010), rgb(0x1f2329))
        text("index.html", .systemFont(ofSize: 24, weight: .bold), gray(0.6), x: 1548, y: 104)
        let font = NSFont.monospacedSystemFont(ofSize: 25, weight: .regular)
        let (tag, plain) = (rgb(0x7fb4e8), gray(0.9))
        let lines: [(String, NSColor)] = [
            ("<main class=", tag), ("  \"\(isEvening ? "evening" : "morning")\">", rgb(0xe0a030)), ("  <h1>", tag), ("    \(headline)", plain), ("  </h1>", tag),
            ("  <p>", tag), ("    Coffee by", plain), ("    the harbour", plain), ("  </p>", tag), ("  <button>", tag),
            ("    \(isEvening ? "See the day" : "See the evening")", plain), ("  </button>", tag), ("</main>", tag)]
        for (i, (line, color)) in lines.enumerated() { text(line, font, color, x: 1548, y: 160 + CGFloat(i) * 44) }
    }

    func drawCafe() {
        let page = NSRect(x: 440, y: 110, width: 1040, height: 930)
        let (sky, ink) = isEvening ? (rgb(0x1d2b4a), rgb(0xfdf1dc)) : (rgb(0xfde9c9), rgb(0x33251a))
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(roundedRect: page, xRadius: 22, yRadius: 22).addClip()
        fill(page, sky)
        fill(NSRect(x: 1230, y: 160, width: 120, height: 120), isEvening ? rgb(0xf4e9c8) : rgb(0xf7b445), radius: 60)
        let time = CACurrentMediaTime()
        let water: [NSColor] = isEvening ? [rgb(0x2c4a78), rgb(0x213a63)] : [rgb(0x7cc0c9), rgb(0x4e9fae)]
        for i in 0...1 {
            let level: CGFloat = i == 0 ? 850 : 920
            let shift = CGFloat(i == 0 ? time * 1.2 : time * -0.9)
            let wave = NSBezierPath()
            wave.move(to: NSPoint(x: page.minX, y: page.maxY))
            for x in stride(from: page.minX, through: page.maxX, by: 8) {
                wave.line(to: NSPoint(x: x, y: level + 14 * sin(x / 70 + shift)))
            }
            wave.line(to: NSPoint(x: page.maxX, y: page.maxY))
            water[i].setFill()
            wave.fill()
        }
        text("TIDEWATER CAFÉ", .systemFont(ofSize: 30, weight: .bold), ink.withAlphaComponent(0.7), x: 960, y: 236, centred: true)
        let font = NSFont.systemFont(ofSize: 92, weight: .bold)
        if isEditing {
            let width = max(80, (headline as NSString).size(withAttributes: [.font: font]).width)
            let box = NSRect(x: 960 - width / 2 - 22, y: title.minY - 2, width: width + 44, height: title.height + 4)
            if isAllSelected { fill(box.insetBy(dx: 12, dy: 8), rgb(0x4d8fd6).withAlphaComponent(0.45)) }
            rgb(0xe0a030).setStroke()
            let edge = NSBezierPath(roundedRect: box, xRadius: 14, yRadius: 14)
            edge.lineWidth = 5
            edge.stroke()
        }
        let drawn = text(headline, font, ink, x: 960, y: title.minY + 4, centred: true)
        if isEditing && !isAllSelected && time.truncatingRemainder(dividingBy: 1) < 0.6 {
            fill(NSRect(x: (headline.isEmpty ? 960 : drawn.maxX) + 3, y: title.minY + 16, width: 6, height: 88), rgb(0xe0a030))
        }
        text("Coffee by the harbour, from 7 am", .systemFont(ofSize: 38), ink, x: 960, y: 452, centred: true)
        fill(button, isEvening ? rgb(0xf4c25b) : rgb(0x33251a), radius: 42)
        text(isEvening ? "See the day" : "See the evening", .systemFont(ofSize: 36, weight: .semibold), isEvening ? rgb(0x33251a) : .white, x: button.midX, y: button.minY + 20, centred: true)
        NSGraphicsContext.restoreGraphicsState()
    }
}

final class App: NSApplication {
    override func sendEvent(_ event: NSEvent) {
        // Events for a process come without a window, so their place is read from the original.
        guard let place = event.cgEvent?.location else { return super.sendEvent(event) }
        switch event.type {
        case .mouseMoved, .leftMouseDragged, .leftMouseUp: cursor = place
        case .leftMouseDown:
            cursor = place
            if button.contains(place) { isEvening.toggle() }
            isEditing = title.contains(place)
            isAllSelected = isEditing
        case .keyDown where isEditing:
            if event.keyCode == 51 {
                headline = isAllSelected ? "" : String(headline.dropLast())
            } else {
                headline = (isAllSelected ? "" : headline) + (event.characters ?? "")
            }
            isAllSelected = false
        case .keyDown, .keyUp, .flagsChanged, .scrollWheel: break
        default: super.sendEvent(event)
        }
    }
}

/// What the window shows, straight from its view, for the Mac's half of the demo. The pointer is drawn
/// where the events arrived, because the Mac's real one stays with whoever is using it.
final class Film {
    static let fps = 15.0
    let ffmpeg = Process(), pipe = Pipe(), started = CACurrentMediaTime()
    var frames = 0
    init(_ path: String) {
        ffmpeg.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        ffmpeg.arguments = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "1920x1080", "-r", "15", "-i", "-",
                            "-c:v", "libx264", "-crf", "14", "-pix_fmt", "yuv420p", path]
        ffmpeg.standardInput = pipe
        try! ffmpeg.run()
    }
    func add(_ view: NSView) {
        let due = Int((CACurrentMediaTime() - started) * Film.fps) + 1
        guard due > frames else { return }
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1920, pixelsHigh: 1080, bitsPerSample: 8, samplesPerPixel: 4,
                                     hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 1920 * 4, bitsPerPixel: 32)!
        view.cacheDisplay(in: view.bounds, to: image)
        if let cursor {
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
            let arrow = NSCursor.arrow.image
            let scale: CGFloat = 3
            let (tip, box) = (NSCursor.arrow.hotSpot, NSSize(width: arrow.size.width * scale, height: arrow.size.height * scale))
            arrow.draw(in: NSRect(x: cursor.x - tip.x * scale, y: 1080 - cursor.y + tip.y * scale - box.height, width: box.width, height: box.height))
            NSGraphicsContext.restoreGraphicsState()
        }
        let data = Data(bytes: image.bitmapData!, count: 1920 * 1080 * 4)
        for _ in frames..<due { pipe.fileHandleForWriting.write(data) }
        frames = due
    }
    func end() {
        try! pipe.fileHandleForWriting.close()
        ffmpeg.waitUntilExit()
    }
}

let app = App.shared as! App
app.setActivationPolicy(.prohibited)
let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
let page = Page()
window.contentView = page
window.animationBehavior = .none
window.setFrameOrigin(NSPoint(x: 30000, y: 30000))
if NSScreen.screens.contains(where: { $0.frame.intersects(window.frame) }) { fatalError("the window would be seen") }
window.orderFrontRegardless()
var film: Film?
Timer.scheduledTimer(withTimeInterval: 1 / 30, repeats: true) { _ in
    look()
    page.needsDisplay = true
    film?.add(page)
}
Thread.detachNewThread {
    while let line = readLine() {
        DispatchQueue.main.async {
            if line.hasPrefix("film ") { film = Film(String(line.dropFirst(5))) }
            if line == "cut" {
                // Waiting runs the timer, which must not find a film any more.
                let done = film
                film = nil
                done?.end()
            }
            let state: [String: Any] = ["headline": headline, "isEvening": isEvening, "isEditing": isEditing, "cursor": cursor.map { [$0.x, $0.y] } ?? [960, 540]]
            print(String(decoding: try! JSONSerialization.data(withJSONObject: state), as: UTF8.self))
            fflush(stdout)
        }
    }
    exit(0)
}
app.run()
