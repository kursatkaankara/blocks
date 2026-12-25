import AppKit

// Drives the real windows with the real compiler; see test.sh.

setvbuf(stdout, nil, _IONBF, 0)
signal(SIGPIPE, SIG_IGN)
UserDefaults.standard.set(true, forKey: "ApplePersistenceIgnoreState")
_ = DocumentController()
let delegate = AppDelegate()
let app = NSApplication.shared
app.delegate = delegate
app.setActivationPolicy(.regular)

var failures = 0

func check(_ ok: Bool, _ what: String, line: Int = #line) {
    if !ok {
        failures += 1
        print("::error file=editor/Tests/main.swift,line=\(line)::\(what)")
    }
}

func equal<T: Equatable>(_ actual: T, _ expected: T, _ what: String = "", line: Int = #line) {
    check(actual == expected, "\(what) is \(actual), expected \(expected)".replacingOccurrences(of: "\n", with: "⏎"), line: line)
}

func turn(_ seconds: Double) {
    let end = Date(timeIntervalSinceNow: seconds)
    repeat {
        if let event = app.nextEvent(matching: .any, until: Date(timeIntervalSinceNow: 0.01), inMode: .default, dequeue: true) {
            app.sendEvent(event)
        }
        app.updateWindows()
    } while Date() < end
}

@discardableResult
func wait(_ what: String, seconds: Double = 20, line: Int = #line, until ready: () -> Bool) -> Bool {
    let end = Date(timeIntervalSinceNow: seconds)
    while !ready() {
        if Date() > end {
            check(false, "waited in vain: \(what)", line: line)
            return false
        }
        turn(0.02)
    }
    return true
}

// Not an argument: AppKit would open it as a document.
let pictures = ProcessInfo.processInfo.environment["PICTURES"].map { URL(fileURLWithPath: $0) }

func picture(_ window: NSWindow?, _ name: String) {
    guard let folder = pictures else { return }
    turn(0.6)
    let shot = Process()
    shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    shot.arguments = ["-x", "-o"] + (window.map { ["-l\($0.windowNumber)"] } ?? []) + [folder.appendingPathComponent(name + ".png").path]
    try? shot.run()
    shot.waitUntilExit()
}

/// If a window hangs, says where and gives up.
var lastSection = "the start"
Thread.detachNewThread {
    Thread.sleep(forTimeInterval: 150)
    print("::error::hangs after \(lastSection)")
    let sample = Process()
    sample.executableURL = URL(fileURLWithPath: "/usr/bin/sample")
    sample.arguments = [String(ProcessInfo.processInfo.processIdentifier), "1", "-mayDie"]
    try? sample.run()
    sample.waitUntilExit()
    exit(2)
}

func section(_ name: String, _ body: () throws -> Void) {
    let start = Date()
    do { try body() } catch { check(false, "\(name): \(error)") }
    lastSection = name
    print(String(format: "%@ (%.1f s)", name, Date().timeIntervalSince(start)))
}

let folder = FileManager.default.temporaryDirectory.appendingPathComponent("Blocks denemesi \(ProcessInfo.processInfo.processIdentifier)")
try! FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

func open(_ name: String, _ text: String) throws -> (Document, EditorController) {
    let url = folder.appendingPathComponent(name)
    try text.write(to: url, atomically: true, encoding: .utf8)
    var opened: Document?
    NSDocumentController.shared.openDocument(withContentsOf: url, display: true) { document, _, error in
        opened = document as? Document
        if let error = error { check(false, "\(name) does not open: \(error)") }
    }
    wait("\(name) opens") { opened?.editor != nil }
    struct NotOpened: Error {}
    guard let document = opened, let editor = document.editor else { throw NotOpened() }
    wait("the first check of \(name)") { !editor.status.stringValue.isEmpty }
    return (document, editor)
}

/// Types the way the keyboard does.
func type(_ text: String, into code: CodeView) {
    for c in text {
        if c == "\n" {
            code.insertNewline(nil)
        } else {
            code.insertText(String(c), replacementRange: NSRange(location: NSNotFound, length: 0))
        }
    }
}

// MARK: Without windows

section("colours") {
    func tokens(_ line: String) -> [String] {
        Language.tokens(in: line).map { "\((line as NSString).substring(with: $0.range)):\($0.token)" }
    }
    equal(tokens("fn total(items: List[Item], n: Int) -> Int # iş"), [
        "fn:keyword", "total:function", "List:type", "Item:type", "Int:type", "Int:type", "# iş:comment",
    ])
    equal(tokens("let ad = \"ş\\n${len(\"a\")} #\" # b"), [
        "let:keyword", "\"ş:string", "\\n:escape", "${:escape", "len:function", "\"a\":string", "}:escape", " #\":string", "# b:comment",
    ])
    equal(tokens("for i in 0..10 x 1.5e3 #{ \"açık"), [
        "for:keyword", "in:keyword", "0:number", "10:number", "1.5e3:number", "\"açık:string",
    ])
    for url in AppDelegate.examples {
        for line in try String(contentsOf: url, encoding: .utf8).components(separatedBy: "\n") {
            var end = 0
            for (range, _) in Language.tokens(in: line) {
                check(range.location >= end && range.location + range.length <= (line as NSString).length, "tokens of \(line)")
                end = range.location + range.length
            }
        }
    }
}

section("indentation agrees with blocks fmt") {
    check(AppDelegate.examples.count >= 5, "the examples are in the application")
    for url in AppDelegate.examples {
        let lines = try String(contentsOf: url, encoding: .utf8).components(separatedBy: "\n")
        equal(Language.missingEnds(lines.joined(separator: "\n")), 0, "missing ends in \(url.lastPathComponent)")
        for (i, line) in lines.enumerated() {
            let word = String(line.trimmingCharacters(in: .whitespaces).prefix { $0.isLetter })
            if let wanted = Language.indentation(of: word, below: Array(lines[..<i])) {
                equal(Language.spaces(before: line), wanted, "\(url.lastPathComponent):\(i + 1) \(line)")
            }
        }
    }
    equal(Language.opensBlock("    let y = if a then b else c"), false)
    equal(Language.opensBlock("    if a then b else c"), false)
    equal(Language.opensBlock("let x = match y # if"), true)
    equal(Language.opensBlock("let x = \"match\""), false)
    equal(Language.indentation(after: "        case none =>"), 12)
    equal(Language.indentation(after: "    let xs = ["), 8)
}

section("small parts") {
    equal(splitArguments("ekle  120 'ev kirası' \"\" a\"b c\"d"), ["ekle", "120", "ev kirası", "", "ab cd"])
    equal(splitArguments("   "), [])
    equal(splitArguments("“iki söz”"), ["iki söz"])

    let text = "Kürşat ş 😀 çok"
    for size in 1 ... 5 {
        var decoder = Utf8Decoder(), result = ""
        let bytes = Array(text.utf8)
        for start in stride(from: 0, to: bytes.count, by: size) {
            result += decoder.decode(bytes[start ..< min(start + size, bytes.count)])
        }
        equal(result + decoder.finish(), text, "in pieces of \(size)")
    }
    var decoder = Utf8Decoder()
    equal(decoder.decode([0x61, 0xC5]) + decoder.finish(), "a\u{FFFD}")

    let samples = ["", "a", "aa", "aba", "x😀y", "x😁y", "ş\nb", "ş\nşb\n", "a\nb\nc", "a\nc"]
    for old in samples {
        for new in samples {
            guard let edit = Edit(from: old, to: new) else {
                equal(old, new)
                continue
            }
            equal((old as NSString).replacingCharacters(in: edit.range, with: edit.text), new, "\(old) to \(new)")
        }
    }
    equal(Problem.fromRun("runtime error[T_X] [in fn:f]: bad: 1\n  --> /a b/c.blk:3:5\n   |\n  = fix_hint: do\n"), Problem(
        severity: "error", code: "T_X", message: "bad: 1", file: "/a b/c.blk", line: 3, col: 5, fixHint: "do", autoFix: nil
    ))
}

// MARK: With windows

app.finishLaunching()
app.activate(ignoringOtherApps: true)
wait("the guide is read") { Language.builtins.count > 50 }
check(Language.builtins["println"]?.hasPrefix("fn println(") == true, "println is explained: \(Language.builtins["println"] ?? "")")

section("a new program") {
    NSDocumentController.shared.newDocument(nil)
    guard let document = NSDocumentController.shared.documents.first as? Document, let editor = document.editor else {
        return check(false, "no document")
    }
    wait("the first check") { editor.status.stringValue == "✓ Hata yok" }
    equal(document.isDocumentEdited, false)
    picture(editor.window, "1-new")

    // It has no file yet, so running asks for one first.
    editor.runProgram(nil)
    wait("the question where to save") { editor.window?.attachedSheet is NSSavePanel }
    let panel = editor.window?.attachedSheet as? NSSavePanel
    equal(panel?.allowedContentTypes.map(\.preferredFilenameExtension), ["blk"])
    equal(panel?.isExtensionHidden, false)
    picture(nil, "1-save")
    panel?.cancel(nil)
    wait("the answer") { editor.window?.attachedSheet == nil }
    turn(0.3)
    check(editor.task == nil && editor.panel.output.string.isEmpty, "nothing runs without a file")

    var saved = false
    document.save(to: folder.appendingPathComponent("ilk program.blk"), ofType: document.fileType!, for: .saveOperation) { error in
        check(error == nil, "saving: \(String(describing: error))")
        saved = true
    }
    wait("the file") { saved }
    editor.runProgram(nil)
    wait("the first run") { editor.panel.output.string.hasPrefix("Merhaba!\nProgram bitti") }
    equal(document.fileURL?.lastPathComponent, "ilk program.blk")
    document.close()
}

section("every menu command exists") {
    let (document, editor) = try open("menu.blk", Language.newFile)
    equal(NSDocumentController.shared.documents.count, 1, "documents besides the untouched new one:")
    let targets: [NSObject?] = [editor.code, editor.window, editor, document, app, NSDocumentController.shared, editor.code.undoManager]
    func visit(_ menu: NSMenu) {
        for item in menu.items {
            if let more = item.submenu { visit(more); continue }
            guard let action = item.action else { continue }
            let known = item.target?.responds(to: action) ?? targets.contains { $0?.responds(to: action) == true }
            // The window passes these two on to its undo manager.
            check(known || ["undo:", "redo:"].contains("\(action)"), "nothing answers to \(menu.title) > \(item.title)")
        }
    }
    visit(app.mainMenu!)
    equal(app.mainMenu!.items.map(\.title), ["Blocks Editor", "Dosya", "Düzen", "Görüntü", "Program", "Pencere", "Yardım"])
    document.close()
}

let program = """
    fn half(n: Int) -> Int
        require n >= 0
        100 / n
    end

    fn main() uses io, env
        println("Argümanlar: ${args()}")
        print("Adın: ")
        let ad = unwrap_or(read_line(), "kimse")
        println("Selam ${ad}")
        if ad == "Ayşe"
            println(half(0))
        end
    end

    """

section("running") {
    let (document, editor) = try open("Örnek ş.blk", program)
    let panel = editor.panel
    panel.arguments.stringValue = "bir \"iki üç\""
    editor.runProgram(nil)
    wait("the question") { panel.output.string.hasSuffix("Adın: ") }
    check(panel.output.string.contains("[\"bir\", \"iki üç\"]"), panel.output.string)
    editor.task?.send("Ömer\n")
    wait("the end") { editor.task == nil }
    check(panel.output.string.contains("Selam Ömer\nProgram bitti ("), panel.output.string)

    editor.runProgram(nil)
    wait("the question") { panel.output.string.hasSuffix("Adın: ") }
    picture(editor.window, "2-input")
    editor.task?.endInput()
    wait("the end") { editor.task == nil }
    check(panel.output.string.contains("Selam kimse\n"), panel.output.string)

    editor.runProgram(nil)
    wait("the question") { panel.output.string.hasSuffix("Adın: ") }
    editor.task?.send("Ayşe\n")
    wait("the crash") { editor.task == nil }
    check(panel.output.string.contains("Program hatayla durdu"), panel.output.string)
    equal(editor.code.problems.map(\.line), [3])
    equal(document.isDocumentEdited, false)
    picture(editor.window, "3-crash")

    editor.panel.output.textStorage.map { storage in
        let link = storage.attribute(.link, at: storage.length - 2, effectiveRange: nil)
        check(link != nil && panel.textView(panel.output, clickedOnLink: link!, at: 0), "the line is a link")
    }
    equal(editor.code.place(of: editor.code.selectedRange().location).line, 3)
    document.close()
}

section("stopping a flood") {
    let (document, editor) = try open("sel.blk", "fn main() uses io\n    while true\n        println(\"çok uzun bir çıktı satırı\")\n    end\nend\n")
    editor.runProgram(nil)
    wait("output") { editor.panel.output.string.count > 100_000 }
    turn(2)
    check(editor.panel.output.string.count <= 400_100, "the output is limited")
    let start = Date()
    editor.stopProgram(nil)
    wait("the stop") { editor.task == nil }
    check(Date().timeIntervalSince(start) < 2, "stopping takes \(Date().timeIntervalSince(start)) s")
    check(editor.panel.output.string.contains("Durduruldu"), "the stop is shown")
    document.close()
}

section("typing") {
    let (document, editor) = try open("yaz.blk", "")
    let code = editor.code
    type("fn buyuk(n: Int) -> Bool\nif n > 10 && true\nreturn true", into: code)
    equal(code.string, "fn buyuk(n: Int) -> Bool\n    if n > 10 && true\n        return true\n    end\nend")
    wait("the mistake is found") { !code.problems.isEmpty }
    equal(code.problems.map(\.line), [2])
    let underline = code.layoutManager?.temporaryAttribute(
        .underlineStyle, atCharacterIndex: code.location(line: 2, column: code.problems[0].col), effectiveRange: nil
    )
    check(underline != nil, "the mistake is underlined")
    picture(editor.window, "4-mistake")
    editor.fixProgram(nil)
    wait("the repair") { !code.string.contains("&&") }
    check(code.string.contains("if n > 10 and true"), code.string)
    check(editor.panel.output.string.contains("1 düzeltme yapıldı"), editor.panel.output.string)

    code.undoManager?.undo()
    check(code.string.contains("&&"), "a repair can be undone")
    code.undoManager?.redo()

    code.load("fn f(a: Int?) -> Int\n    \nend")
    code.setSelectedRange(NSRange(location: 25, length: 0))
    type("match a\ncase some(n) => n\ncase none =>\n0", into: code)
    equal(code.string, "fn f(a: Int?) -> Int\n    match a\n        case some(n) => n\n        case none =>\n            0\n    end\nend")
    type("\nif true\n1\nelse\n2", into: code)
    check(code.string.contains("            if true\n                1\n            else\n                2\n            end\n    end\nend"), code.string)

    code.load("")
    type("fn f() -> Int\nif true\nreturn 1\nend\n2\nend\n", into: code)
    equal(code.string, "fn f() -> Int\n    if true\n        return 1\n    end\n    2\nend\n", "typed with its ends")

    code.load("fn f()\n    a\n\n    b\nend")
    code.setSelectedRange(NSRange(location: 7, length: 10))
    code.toggleComment(nil)
    equal(code.string, "fn f()\n    # a\n\n    # b\nend")
    code.toggleComment(nil)
    equal(code.string, "fn f()\n    a\n\n    b\nend")
    code.insertTab(nil)
    equal(code.string, "fn f()\n        a\n\n        b\nend")
    code.insertBacktab(nil)
    code.insertBacktab(nil)
    equal(code.string, "fn f()\na\n\nb\nend")
    code.load("        x")
    code.setSelectedRange(NSRange(location: 8, length: 0))
    code.deleteBackward(nil)
    equal(code.string, "    x")

    code.load("fn hesapla()\nend\n\nhes")
    code.setSelectedRange(NSRange(location: code.length, length: 0))
    var index = 0
    equal(code.completions(forPartialWordRange: code.rangeForUserCompletion, indexOfSelectedItem: &index) ?? [], ["hesapla"])
    document.updateChangeCount(.changeCleared)
    document.close()
}

section("verifying") {
    let text = "fn gecti(puan: Int) -> Bool\n    puan >= 50\nend\n\ntest \"geçer\"\n    assert gecti(80)\n    assert not gecti(10)\nend\n"
    let (document, editor) = try open("not.blk", text)
    editor.verifyProgram(nil)
    wait("the warning") { editor.task == nil && !editor.panel.problems.isEmpty }
    equal(editor.panel.problems.map(\.code), ["W_UNPINNED"])
    equal(editor.panel.tab, .problems)
    picture(editor.window, "5-unpinned")
    let list = editor.panel.list.textStorage!
    var link: Any?
    list.enumerateAttribute(.link, in: NSRange(location: 0, length: list.length)) { value, _, _ in link = value ?? link }
    check(link != nil && editor.panel.textView(editor.panel.list, clickedOnLink: link!, at: 0), "the test can be added")
    wait("the second report") { editor.status.stringValue == "✓ Doğrulandı" }
    check(editor.source.contains("gecti(50)"), editor.source)
    turn(0.8)
    equal(editor.status.stringValue, "✓ Doğrulandı", "the status after a while")
    check(try String(contentsOf: document.fileURL!, encoding: .utf8).contains("gecti(50)"), "and is saved")
    picture(editor.window, "6-verified")

    editor.code.change(to: text.replacingOccurrences(of: "gecti(80)", with: "gecti(20)"))
    editor.verifyProgram(nil)
    wait("the failure") { editor.panel.output.string.contains("✗ 1 test başarısız") }
    document.close()
}

section("formatting keeps the caret") {
    let (document, editor) = try open("bicim.blk", "fn f()->Int\n  let a=1\n  a+1\nend\n")
    editor.code.setSelectedRange(NSRange(location: editor.code.location(line: 3, column: 6), length: 0))
    editor.formatProgram(nil)
    wait("the format") { editor.source == "fn f() -> Int\n    let a = 1\n    a + 1\nend\n" }
    equal(editor.code.place(of: editor.code.selectedRange().location).line, 3)
    document.updateChangeCount(.changeCleared)
    document.close()
}

section("changes from outside") {
    let (document, editor) = try open("disari.blk", "fn main()\nend\n")
    for (i, atomically) in [true, false].enumerated() {
        turn(1.1)
        let text = "# \(i)\nfn main()\nend\n"
        try text.write(to: document.fileURL!, atomically: atomically, encoding: .utf8)
        wait("the new text", seconds: 5) { editor.source == text }
        equal(document.isDocumentEdited, false)
    }
    type("#", into: editor.code)
    turn(0.1)
    equal(document.isDocumentEdited, true)
    wait("autosave", seconds: 10) { (try? String(contentsOf: document.fileURL!, encoding: .utf8)) == editor.source }
    document.close()
}

section("an imported file") {
    try "fn iki() -> Int\n    \"2\"\nend\n".write(to: folder.appendingPathComponent("lib.blk"), atomically: true, encoding: .utf8)
    let (document, editor) = try open("ana.blk", "import \"lib.blk\"\n\nfn main()\nend\n")
    wait("the problem") { !editor.panel.problems.isEmpty }
    equal(editor.code.problems.count, 0, "problems shown in the wrong file:")
    check(editor.panel.list.string.contains("lib.blk, satır 2"), editor.panel.list.string)
    document.close()
}

section("building") {
    let (document, editor) = try open("derle.blk", "fn main() uses io\n    println(\"derlendi\")\nend\n")
    let target = folder.appendingPathComponent("derle program")
    editor.build(document.fileURL!, to: target)
    wait("the build", seconds: 60) { editor.task == nil }
    check(editor.panel.output.string.contains("Hazır: "), editor.panel.output.string)
    let run = Process(), pipe = Pipe()
    run.executableURL = target
    run.standardOutput = pipe
    try run.run()
    equal(String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self), "derlendi\n")
    document.close()
}

section("the agent") {
    let started = Agent.isOn
    defer { Agent.isOn = started }
    Agent.isOn = false
    let (document, editor) = try open("Kürşat'ın dosyası.blk", "fn main()\nend\n")
    func buttons() -> [String] { editor.window?.toolbar?.items.map(\.itemIdentifier.rawValue) ?? [] }
    let menuItem = NSMenuItem(title: "", action: #selector(EditorController.openAgent(_:)), keyEquivalent: "")
    check(!buttons().contains("agent") && !editor.validateMenuItem(menuItem), "the agent is off at first")

    delegate.showSettings()
    let settings = Settings.shared
    equal(settings.agent.state, .off)
    settings.agent.performClick(nil)
    equal(Agent.isOn, true)
    equal(buttons().last, "agent")
    check(editor.validateMenuItem(menuItem), "the menu item works")
    picture(settings.window, "12-settings")
    picture(editor.window, "13-button")
    settings.agent.performClick(nil)
    check(!buttons().contains("agent"), "the button goes")
    settings.agent.performClick(nil)
    equal(buttons().filter { $0 == "agent" }.count, 1, "agent buttons")
    settings.close()

    // The script, with a program in place of Claude Code that writes down how it was started.
    let bin = folder.appendingPathComponent("bin"), log = folder.appendingPathComponent("log")
    try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
    func standIn(at url: URL, then more: String) throws {
        let text = "#!/bin/bash\n{ pwd; printf '%s\\n' \"$@\"; } > \(Agent.quoted(log.path + ".new"))\n"
            + "mv \(Agent.quoted(log.path + ".new")) \(Agent.quoted(log.path))\n" + more
        try text.write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }
    func checkLog() throws {
        let lines = try String(contentsOf: log, encoding: .utf8).components(separatedBy: "\n")
        equal(URL(fileURLWithPath: lines[0]).lastPathComponent, folder.lastPathComponent, "the folder")
        equal(lines[1], "--mcp-config")
        let server = try JSONSerialization.jsonObject(with: Data(lines[2].utf8)) as? [String: [String: [String: Any]]]
        equal(server?["mcpServers"]?["blocks"]?["command"] as? String, Compiler.url.path)
        check(lines.contains { $0.contains("`Kürşat'ın dosyası.blk` open there") }, "the agent knows the open file")
    }
    try standIn(at: bin.appendingPathComponent("claude"), then: "")
    let command = folder.appendingPathComponent("Ajan.command"), note = folder.appendingPathComponent("not 'defteri'")
    try Agent.script(for: document.fileURL!, note: note, frame: NSRect(x: 1, y: 2, width: 3, height: 4))
        .write(to: command, atomically: true, encoding: .utf8)
    let run = Process(), output = Pipe()
    run.executableURL = URL(fileURLWithPath: "/bin/bash")
    run.arguments = [command.path]
    run.environment = ["PATH": bin.path + ":/usr/bin:/bin", "HOME": folder.path, "TERM": "xterm"]
    run.standardOutput = output
    try run.run()
    let printed = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    run.waitUntilExit()
    equal(run.terminationStatus, 0, "the script")
    check(printed.hasPrefix("\u{1b}[3;1;2t\u{1b}[4;4;3t"), "the window moves")
    equal(try String(contentsOf: note, encoding: .utf8), "\(run.processIdentifier)\n", "the process")
    check(!FileManager.default.fileExists(atPath: command.path), "the script removes itself")
    try checkLog()

    // In Terminal, where only a throwaway Mac gets the stand-in.
    if ProcessInfo.processInfo.environment["CI"] == "true" {
        let home = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".local/bin")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        try FileManager.default.removeItem(at: log)
        try standIn(at: home.appendingPathComponent("claude"), then: "echo burada; exec sleep 60\n")
        editor.openAgent(nil)
        wait("the agent in Terminal", seconds: 30) { FileManager.default.fileExists(atPath: log.path) }
        try checkLog()
        turn(1)
        picture(nil, "14-terminal")
        let free = editor.window!.screen!.visibleFrame
        if free.width >= 1100 {
            check(editor.window!.frame.maxX <= free.maxX - 480, "the editor makes room")
            let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
            let terminal = windows.first { $0[kCGWindowOwnerName as String] as? String == "Terminal" && $0[kCGWindowLayer as String] as? Int == 0 }
            let bounds = terminal?[kCGWindowBounds as String] as? [String: CGFloat] ?? [:]
            check((bounds["X"] ?? 0) >= editor.window!.frame.maxX - 20, "Terminal is beside the editor: \(bounds)")
        }
        try FileManager.default.removeItem(at: log)
        editor.openAgent(nil)
        turn(3)
        check(!FileManager.default.fileExists(atPath: log.path), "one agent for a folder is enough")
        try FileManager.default.removeItem(at: home.appendingPathComponent("claude"))
    }
    document.close()
}

section("dark, large, and long") {
    app.appearance = NSAppearance(named: .darkAqua)
    let text = try String(contentsOf: AppDelegate.examples.last!, encoding: .utf8)
    Document.open(text, named: "Örnek")
    let editor = (NSDocumentController.shared.documents.last as? Document)?.editor
    wait("the check") { editor?.status.stringValue == "✓ Hata yok" }
    picture(editor?.window, "7-dark")
    let (second, _) = try open("ikinci.blk", "fn main()\nend\n")
    picture(second.editor?.window, "8-tabs")
    delegate.showGuide()
    picture(nil, "9-guide")
    editor?.window?.makeKeyAndOrderFront(nil)

    // Every key press has to stay quick in a long file.
    guard let code = editor?.code else { return }
    code.load(String(repeating: text, count: 5000 / text.components(separatedBy: "\n").count + 1))
    code.setSelectedRange(NSRange(location: code.length / 2, length: 0))
    let start = Date()
    for _ in 0 ..< 20 { type("a", into: code) }
    code.displayIfNeeded()
    let each = Date().timeIntervalSince(start) / 20
    code.go(toLine: 2500, column: 9)
    let find = NSMenuItem()
    find.tag = NSTextFinder.Action.showReplaceInterface.rawValue
    code.performTextFinderAction(find)
    picture(editor?.window, "11-find")
    print(String(format: "  %.1f ms per key in %d lines", each * 1000, code.lineStarts.count))
    check(each < 0.03, "typing is slow: \(each) s per key")
}

try? FileManager.default.removeItem(at: folder)
print(failures == 0 ? "ok" : "\(failures) failed")
exit(failures == 0 ? 0 : 1)
