import AppKit

/// One window: the code, the buttons above it, and the panel below it.
final class EditorController: NSWindowController, NSWindowDelegate, NSToolbarDelegate, NSTextViewDelegate,
    NSSplitViewDelegate, NSMenuItemValidation, NSToolbarItemValidation {
    let code = CodeView()
    let panel = Panel()
    let status = NSTextField(labelWithString: "")
    let help = NSTextField(labelWithString: "")
    private let place = NSTextField(labelWithString: "")
    private let split = NSSplitView()

    /// The program, verification, or build at work.
    private(set) var task: Program?
    private var checking: Program?
    /// Counts changes of the text: an answer about an older text is dropped.
    private var edits = 0
    /// Counts everything that is going to update the problems: only the latest may do so.
    private var round = 0
    private var afterSave: ((URL) -> Void)?

    init(text: String) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 940, height: 700),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true
        )
        window.minSize = NSSize(width: 620, height: 400)
        window.tabbingMode = .preferred
        window.center()
        super.init(window: window)
        window.delegate = self
        buildContent(of: window)
        buildToolbar(of: window)
        shouldCascadeWindows = true
        windowFrameAutosaveName = "Editor"

        code.load(text)
        code.delegate = self
        code.setSelectedRange(NSRange(location: 0, length: 0))
        window.initialFirstResponder = code
        panel.follow = { [weak self] in self?.follow($0) }
        panel.run = { [weak self] in self?.runProgram(nil) }
        panel.send = { [weak self] in self?.task?.send($0) }
        panel.endInput = { [weak self] in self?.task?.endInput() }
        panel.setRunning(false)
        showPlace()
        NotificationCenter.default.addObserver(self, selector: #selector(showAgentButton), name: Agent.changed, object: nil)
    }

    /// Only the document knows the folder that imports are read from.
    override var document: AnyObject? {
        didSet { if document != nil { check() } }
    }

    required init?(coder: NSCoder) { nil }

    private func buildContent(of window: NSWindow) {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        scroll.autohidesScrollers = true
        scroll.backgroundColor = Theme.background
        scroll.documentView = code
        let editor = NSStackView(views: [Gutter(for: code), scroll])
        editor.spacing = 0
        editor.alignment = .top
        for view in editor.arrangedSubviews {
            view.heightAnchor.constraint(equalTo: editor.heightAnchor).isActive = true
        }

        split.isVertical = false
        split.dividerStyle = .thin
        split.delegate = self
        split.addArrangedSubview(editor)
        split.addArrangedSubview(panel)
        split.setHoldingPriority(.init(200), forSubviewAt: 0)
        split.setHoldingPriority(.init(260), forSubviewAt: 1)

        for label in [status, help, place] {
            label.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
            label.lineBreakMode = .byTruncatingTail
            label.textColor = .secondaryLabelColor
        }
        status.setContentCompressionResistancePriority(.required, for: .horizontal)
        place.setContentCompressionResistancePriority(.required, for: .horizontal)
        help.setContentCompressionResistancePriority(.init(1), for: .horizontal)
        help.setContentHuggingPriority(.init(1), for: .horizontal)
        help.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
        let foot = NSStackView(views: [status, help, place])
        foot.spacing = 16
        foot.edgeInsets = NSEdgeInsets(top: 4, left: 12, bottom: 5, right: 12)
        let bar = Bar(around: foot)

        let content = NSView()
        for view in [split, bar] {
            view.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(view)
            view.leadingAnchor.constraint(equalTo: content.leadingAnchor).isActive = true
            view.trailingAnchor.constraint(equalTo: content.trailingAnchor).isActive = true
        }
        NSLayoutConstraint.activate([
            split.topAnchor.constraint(equalTo: content.topAnchor),
            bar.topAnchor.constraint(equalTo: split.bottomAnchor),
            bar.bottomAnchor.constraint(equalTo: content.bottomAnchor),
        ])
        window.contentView = content
        content.layoutSubtreeIfNeeded()
        split.setPosition(split.bounds.height - 210, ofDividerAt: 0)
    }

    func splitView(_ view: NSSplitView, constrainMinCoordinate proposed: CGFloat, ofSubviewAt divider: Int) -> CGFloat {
        120
    }

    func splitView(_ view: NSSplitView, constrainMaxCoordinate proposed: CGFloat, ofSubviewAt divider: Int) -> CGFloat {
        view.bounds.height - 90
    }

    var source: String { code.string }

    private var file: URL? { (document as? Document)?.fileURL }

    /// The path the compiler is told; unsaved programs get one that does not exist.
    private var path: URL {
        file ?? FileManager.default.temporaryDirectory.appendingPathComponent("Başlıksız.blk")
    }

    private var folder: URL { path.deletingLastPathComponent() }

    // MARK: Toolbar and menus

    private struct Button {
        let title: String, symbol: String, tip: String, action: Selector
    }

    private static let buttons: [NSToolbarItem.Identifier: Button] = [
        .init("run"): Button(title: "Çalıştır", symbol: "play.fill", tip: "Kaydeder ve çalıştırır (⌘R)", action: #selector(runProgram)),
        .init("stop"): Button(title: "Durdur", symbol: "stop.fill", tip: "Çalışan programı durdurur (⌘.)", action: #selector(stopProgram)),
        .init("verify"): Button(
            title: "Doğrula", symbol: "checkmark.seal",
            tip: "Testleri ve üretilmiş girdileri çalıştırır, test edilmemiş yerleri gösterir (⌘U)", action: #selector(verifyProgram)
        ),
        .init("fix"): Button(
            title: "Onar", symbol: "wand.and.stars", tip: "Tek bir doğru karşılığı olan hataları düzeltir (⇧⌘E)", action: #selector(fixProgram)
        ),
        .init("format"): Button(title: "Biçimlendir", symbol: "text.alignleft", tip: "Kodu standart biçime getirir (⇧⌘F)", action: #selector(formatProgram)),
        .init("build"): Button(
            title: "Derle", symbol: "hammer", tip: "Tek başına çalışan bir Mac programı oluşturur (⌘B)", action: #selector(buildProgram)
        ),
        agent: Button(
            title: "Ajan", symbol: "sparkles", tip: "Bu klasörde bir yapay zekâ ajanı açar: ne istediğini yaz, kodu o yazsın (⌘J)",
            action: #selector(openAgent)
        ),
    ]
    private static let agent = NSToolbarItem.Identifier("agent")
    private static var order: [NSToolbarItem.Identifier] {
        ["run", "stop", "verify", "", "fix", "format", "build"].map { $0.isEmpty ? .space : .init($0) } + (Agent.isOn ? [agent] : [])
    }

    private func buildToolbar(of window: NSWindow) {
        let toolbar = NSToolbar(identifier: "Editor")
        toolbar.delegate = self
        toolbar.displayMode = .iconAndLabel
        toolbar.allowsUserCustomization = false
        window.toolbar = toolbar
        window.toolbarStyle = .unified
    }

    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] { Self.order }
    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] { Self.order }

    @objc private func showAgentButton() {
        guard let toolbar = window?.toolbar else { return }
        let index = toolbar.items.firstIndex { $0.itemIdentifier == Self.agent }
        if let index = index, !Agent.isOn {
            toolbar.removeItem(at: index)
        } else if index == nil, Agent.isOn {
            toolbar.insertItem(withItemIdentifier: Self.agent, at: toolbar.items.count)
        }
    }

    func toolbar(
        _ toolbar: NSToolbar, itemForItemIdentifier id: NSToolbarItem.Identifier, willBeInsertedIntoToolbar: Bool
    ) -> NSToolbarItem? {
        guard let button = Self.buttons[id] else { return nil }
        let item = NSToolbarItem(itemIdentifier: id)
        item.label = button.title
        item.toolTip = button.tip
        item.image = NSImage(systemSymbolName: button.symbol, accessibilityDescription: button.title)
        item.isBordered = true
        item.target = self
        item.action = button.action
        return item
    }

    func validateToolbarItem(_ item: NSToolbarItem) -> Bool { isEnabled(item.action) }
    func validateMenuItem(_ item: NSMenuItem) -> Bool { isEnabled(item.action) }

    private func isEnabled(_ action: Selector?) -> Bool {
        switch action {
        case #selector(stopProgram): return task != nil
        case #selector(runProgram), #selector(verifyProgram), #selector(buildProgram): return task == nil
        case #selector(openAgent): return Agent.isOn
        default: return true
        }
    }

    // MARK: Checking while typing

    func textDidChange(_ notification: Notification) {
        guard (notification.object as? NSTextView) === code else { return }
        edits += 1
        round += 1
        code.gutter?.resize()
        let now = round
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { [weak self] in
            guard let self = self, self.round == now else { return }
            self.check()
        }
    }

    func textViewDidChangeSelection(_ notification: Notification) {
        guard (notification.object as? NSTextView) === code else { return }
        showPlace()
    }

    private func showPlace() {
        let (line, column) = code.place(of: code.selectedRange().location)
        place.stringValue = "Satır \(line), Sütun \(column)"
        let problem = code.problems.first { $0.line == line }
        help.stringValue = problem.map { $0.message.components(separatedBy: "\n")[0] } ?? Language.builtins[code.nameAtCaret] ?? ""
        help.toolTip = help.stringValue
    }

    /// Shows what the compiler says about the text as it is now, saved or not.
    func check(then: ((Bool) -> Void)? = nil) {
        checking?.stop()
        round += 1
        let now = round
        checking = Compiler.call(["check", path.path, "--stdin", "--json"], in: folder, input: source) { [weak self] _, output, _ in
            guard let self = self, self.round == now else { return }
            self.checking = nil
            guard let report = Report(output) else {
                self.show([], summary: "Kod denetlenemedi")
                self.status.textColor = Theme.error
                then?(true) // running it shows what is wrong
                return
            }
            self.show(report.problems)
            then?(report.ok)
        }
    }

    private func show(_ problems: [Problem], summary: String? = nil) {
        panel.file = path.path
        panel.show(problems: problems)
        code.problems = problems.filter { !panel.isOtherFile($0) }
        let errors = problems.filter(\.isError).count, warnings = problems.count - errors
        status.textColor = errors > 0 ? Theme.error : warnings > 0 ? Theme.warning : Theme.success
        var parts: [String] = []
        if errors > 0 { parts.append("\(errors) hata") }
        if warnings > 0 { parts.append("\(warnings) uyarı") }
        status.stringValue = summary ?? (parts.isEmpty ? "✓ Hata yok" : "● " + parts.joined(separator: ", "))
        showPlace()
    }

    private func follow(_ link: Panel.Link) {
        switch link {
        case .place(let problem):
            guard panel.isOtherFile(problem), let path = problem.file else {
                return code.go(toLine: problem.line, column: problem.col)
            }
            NSDocumentController.shared.openDocument(withContentsOf: URL(fileURLWithPath: path), display: true) { document, _, _ in
                (document as? Document)?.editor?.code.go(toLine: problem.line, column: problem.col)
            }
        case .addTest(let test):
            var end = source
            while end.hasSuffix("\n") { end.removeLast() }
            code.change(to: end + "\n\n" + test + "\n")
            DispatchQueue.main.async { [weak self] in self?.verifyProgram(nil) }
        case .reveal(let url):
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }

    // MARK: Commands

    /// Programs run from their file, so that is brought up to date first.
    private func save(then: @escaping (URL) -> Void) {
        guard let document = document as? Document else { return }
        // `isDocumentEdited` learns of a change only when the current event is over.
        if let url = document.fileURL, (try? Data(contentsOf: url)) == Data(source.utf8) { return then(url) }
        afterSave = then
        document.save(withDelegate: self, didSave: #selector(document(_:didSave:contextInfo:)), contextInfo: nil)
    }

    @objc private func document(_ document: NSDocument, didSave: Bool, contextInfo: UnsafeMutableRawPointer?) {
        let next = afterSave
        afterSave = nil
        if didSave, let url = document.fileURL { next?(url) }
    }

    /// Saves and checks; goes on only if the program has no errors.
    private func prepare(then: @escaping (URL) -> Void) {
        guard task == nil else { return }
        save { [weak self] url in
            self?.check { ok in
                guard let self = self, self.task == nil else { return }
                if ok {
                    then(url)
                } else {
                    self.panel.select(.problems)
                }
            }
        }
    }

    @objc func runProgram(_ sender: Any?) {
        prepare { [weak self] url in self?.run(url) }
    }

    private func run(_ url: URL) {
        panel.clearOutput()
        panel.select(.output)
        let started = Date(), now = edits
        var errors = ""
        task = Program.start(
            ["run", url.path, "--"] + splitArguments(panel.arguments.stringValue), in: folder,
            received: { [weak self] text, isError in
                if isError { errors += text }
                self?.panel.append(text, isError ? .error : .output)
            },
            done: { [weak self] status in
                guard let self = self else { return }
                let seconds = String(format: "%.2f", locale: Locale(identifier: "tr"), Date().timeIntervalSince(started))
                let stopped = self.task?.wasStopped ?? false
                self.finish()
                if !(self.panel.output.string.isEmpty || self.panel.output.string.hasSuffix("\n")) { self.panel.append("\n") }
                if stopped {
                    self.panel.append("Durduruldu (\(seconds) sn)\n", .note)
                } else if status == 0 {
                    self.panel.append("Program bitti (\(seconds) sn)\n", .note)
                } else {
                    self.panel.append("Program hatayla durdu (\(seconds) sn)", .note)
                    if let problem = Problem.fromRun(errors), self.edits == now {
                        self.show([problem])
                        self.panel.append("  ", .note)
                        self.panel.append("Satır \(problem.line)", link: .place(problem))
                    }
                    self.panel.append("\n")
                }
            }
        )
        if task != nil { begin(input: true) }
    }

    private func begin(input: Bool) {
        panel.setRunning(input)
        window?.toolbar?.validateVisibleItems()
    }

    private func finish() {
        task = nil
        panel.setRunning(false)
        window?.toolbar?.validateVisibleItems()
    }

    @objc func stopProgram(_ sender: Any?) {
        task?.stop()
    }

    @objc func verifyProgram(_ sender: Any?) {
        guard task == nil else { return }
        save { [weak self] url in self?.verify(url) }
    }

    private func verify(_ url: URL) {
        checking?.stop()
        round += 1
        let now = round
        status.textColor = .secondaryLabelColor
        status.stringValue = "Doğrulanıyor…"
        task = Compiler.call(["verify", url.path, "--json"], in: folder) { [weak self] _, output, errors in
            guard let self = self else { return }
            let stopped = self.task?.wasStopped ?? false
            self.finish()
            guard self.round == now else { return }
            if stopped { return self.check() }
            self.panel.clearOutput()
            guard let report = Report(output) else {
                self.panel.select(.output)
                self.panel.append(output + errors, .error)
                return self.check()
            }
            let problems = report.problems
            self.show(problems, summary: report.ok && problems.isEmpty ? "✓ Doğrulandı" : nil)
            self.panel.append(report.summary, report.ok ? .success : .error)
            self.panel.select(problems.isEmpty ? .output : .problems)
        }
        if task != nil { begin(input: false) }
    }

    @objc func fixProgram(_ sender: Any?) {
        let now = edits
        Compiler.call(["fix", path.path, "--stdin", "--json"], in: folder, input: source) { [weak self] _, output, errors in
            guard let self = self, self.edits == now else { return }
            guard let report = Report(output), let text = report.text else {
                return self.panel.append(output + errors, .error)
            }
            self.code.change(to: text)
            let fixes = report.appliedFixes ?? []
            self.panel.clearOutput()
            self.panel.append(fixes.isEmpty ? "Kendiliğinden düzeltilebilecek bir hata yok.\n" : "\(fixes.count) düzeltme yapıldı:\n", .note)
            for fix in fixes {
                self.panel.append("  - \(fix.before)\n", .error)
                self.panel.append("  + \(fix.after)\n", .success)
            }
            self.check { ok in self.panel.select(fixes.isEmpty && !ok ? .problems : .output) }
        }
    }

    @objc func formatProgram(_ sender: Any?) {
        let now = edits
        Compiler.call(["fmt", path.path, "--stdin"], in: folder, input: source) { [weak self] status, output, _ in
            guard let self = self, self.edits == now else { return }
            if status == 0 { self.code.change(to: output) }
            self.check { _ in if status != 0 { self.panel.select(.problems) } }
        }
    }

    @objc func buildProgram(_ sender: Any?) {
        prepare { [weak self] url in
            guard let self = self, let window = self.window else { return }
            let save = NSSavePanel()
            save.message = "Program nereye yazılsın?"
            save.prompt = "Derle"
            save.nameFieldStringValue = url.deletingPathExtension().lastPathComponent
            save.directoryURL = self.folder
            save.beginSheetModal(for: window) { answer in
                guard answer == .OK, let target = save.url else { return }
                self.build(url, to: target)
            }
        }
    }

    func build(_ url: URL, to target: URL) {
        guard task == nil else { return }
        panel.clearOutput()
        panel.select(.output)
        panel.append("Derleniyor…\n", .note)
        task = Compiler.call(["build", url.path, "-o", target.path], in: folder) { [weak self] status, output, errors in
            guard let self = self else { return }
            let stopped = self.task?.wasStopped ?? false
            self.finish()
            if stopped {
                self.panel.append("Durduruldu\n", .note)
            } else if status == 0 {
                self.panel.append("Hazır: \(target.path)\n", .success)
                self.panel.append("Finder'da göster", link: .reveal(target))
                self.panel.append("\nTerminal'de çalıştırmak için dosyayı pencereye sürükle ve Enter'a bas.\n", .note)
            } else {
                self.panel.append(errors + output, .error)
            }
        }
        if task != nil { begin(input: false) }
    }

    @objc func openAgent(_ sender: Any?) {
        save { [weak self] url in
            do {
                try Agent.open(for: url, beside: self?.window)
            } catch {
                NSApp.presentError(error)
            }
        }
    }

    @objc func goToLine(_ sender: Any?) {
        guard let window = window else { return }
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 120, height: 22))
        let alert = NSAlert()
        alert.messageText = "Satıra git"
        alert.accessoryView = field
        alert.addButton(withTitle: "Git")
        alert.addButton(withTitle: "Vazgeç")
        alert.window.initialFirstResponder = field
        alert.beginSheetModal(for: window) { [weak self] answer in
            guard answer == .alertFirstButtonReturn, field.integerValue > 0 else { return }
            self?.code.go(toLine: field.integerValue, column: 1)
        }
    }

    func windowWillClose(_ notification: Notification) {
        checking?.stop()
        task?.stop()
    }
}

extension Report {
    /// The result of `blocks verify` in a sentence or two.
    var summary: String {
        if !ok {
            if let failed = testsFailed, !failed.isEmpty { return "✗ \(failed.count) test başarısız, \(testsPassed ?? 0) test geçti.\n" }
            if stage == "fuzz" { return "✗ Testler geçti, ama üretilen bir girdi programı bozuyor.\n" }
            return "✗ Doğrulanamadı.\n"
        }
        var lines = ["✓ \(testsPassed ?? 0) test geçti."]
        if let count = functionsFuzzed, count > 0 { lines.append("  \(count) fonksiyon üretilmiş girdilerle denendi.") }
        if let parts = changesNoticed?.split(separator: "/"), parts.count == 2, parts[1] != "0" {
            lines.append("  Koddaki \(parts[1]) küçük değişiklikten \(parts[0]) tanesini testler fark ediyor.")
        }
        if !problems.isEmpty { lines.append("  \(problems.count) uyarı var: Sorunlar bölümüne bak.") }
        return lines.joined(separator: "\n") + "\n"
    }
}
