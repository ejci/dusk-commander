// Baseline for the M1 startup criterion (SPEC §5): the smallest native AppKit app that opens one
// window. It prints the same marks as Dusk Commander (`main`, `app launched`, `first frame`), in ms since the
// kernel started the process. Built and run by `cargo xtask startup`.

import AppKit
import Darwin

func sinceStart() -> Double {
    var info = proc_bsdinfo()
    _ = proc_pidinfo(getpid(), PROC_PIDTBSDINFO, 0, &info, Int32(MemoryLayout<proc_bsdinfo>.size))
    var now = timeval()
    gettimeofday(&now, nil)
    let start = Double(info.pbi_start_tvsec) * 1000 + Double(info.pbi_start_tvusec) / 1000
    return Double(now.tv_sec) * 1000 + Double(now.tv_usec) / 1000 - start
}

func mark(_ name: String) {
    FileHandle.standardError.write("\(name) ms=\(sinceStart())\n".data(using: .utf8)!)
}

final class View: NSView {
    private var reported = false
    override func draw(_ dirtyRect: NSRect) {
        NSColor.windowBackgroundColor.setFill()
        dirtyRect.fill()
        if !reported {
            reported = true
            DispatchQueue.main.async { mark("first frame") }
        }
    }
}

final class Delegate: NSObject, NSApplicationDelegate {
    var window: NSWindow!
    func applicationDidFinishLaunching(_ notification: Notification) {
        mark("app launched")
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1280, height: 800),
            styleMask: [.titled, .closable, .resizable, .miniaturizable],
            backing: .buffered, defer: false)
        window.contentView = View()
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
}

mark("main")
let app = NSApplication.shared
let delegate = Delegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
