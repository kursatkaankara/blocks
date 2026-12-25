import AppKit

signal(SIGPIPE, SIG_IGN) // a program may end while it is still being sent text
_ = DocumentController() // the first one becomes the shared one
let delegate = AppDelegate()
NSApplication.shared.delegate = delegate
NSApplication.shared.run()
