// Private Cocoa field for the opt-in native input test. Observe only our own text.
import AppKit

if let session = CGSessionCopyCurrentDictionary() as? [String: Any],
   session["CGSSessionScreenIsLocked"] as? Bool == true {
    FileHandle.standardError.write(Data("Test requires an unlocked desktop.\n".utf8))
    exit(1)
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 90),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Lazycat Remote keyboard regression"
let field = NSTextView(frame: window.contentView!.bounds)
field.isRichText = false
window.contentView = field
window.center()
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(field)
app.activate(ignoringOtherApps: true)

var focused = false
let deadline = Date().addingTimeInterval(60)
Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { _ in
    guard Date() < deadline else { exit(1) }
    guard window.isKeyWindow, window.firstResponder === field else {
        if focused { exit(1) }
        return
    }
    focused = true
    FileHandle.standardOutput.write(try! JSONEncoder().encode(field.string) + Data([10]))
}
app.run()
