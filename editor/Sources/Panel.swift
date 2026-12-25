import AppKit

/// Below the code: what the program prints, and what the compiler found.
final class Panel: NSView, NSTextViewDelegate, NSTextFieldDelegate {
    enum Tab: Int { case output, problems }
    enum Style { case output, error, note, success }

    /// What a click in the panel asks for.
    enum Link {
        case place(Problem)
        case addTest(String)
        case reveal(URL)
    }

    let arguments = NSTextField()
    let input = NSTextField()
    let output = Panel.textView()
    let list = Panel.textView()
    private let tabs = NSSegmentedControl(labels: ["Çıktı", "Sorunlar"], trackingMode: .selectOne, target: nil, action: nil)
    private let inputRow = NSStackView()
    private var links: [Link] = []

    var follow: (Link) -> Void = { _ in }
    var send: (String) -> Void = { _ in }
    var endInput: () -> Void = {}
    var run: () -> Void = {}

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 600, height: 200))
        tabs.target = self
        tabs.action = #selector(tabChanged)
        tabs.selectedSegment = 0
        tabs.segmentStyle = .automatic

        let label = NSTextField(labelWithString: "Argümanlar:")
        label.textColor = .secondaryLabelColor
        label.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        arguments.placeholderString = "örn. ekle 120 market"
        arguments.toolTip = "Program çalışırken args() ile okunur. Boşluk içeren bir değeri tırnağa al."
        arguments.setAccessibilityLabel("Argümanlar")
        arguments.controlSize = .small
        arguments.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
        arguments.delegate = self
        arguments.widthAnchor.constraint(lessThanOrEqualToConstant: 260).isActive = true
        let wide = arguments.widthAnchor.constraint(equalToConstant: 260)
        wide.priority = .defaultLow
        wide.isActive = true
        let clear = NSButton(
            image: NSImage(systemSymbolName: "trash", accessibilityDescription: "Çıktıyı temizle")!,
            target: self, action: #selector(clearOutput)
        )
        clear.isBordered = false
        clear.toolTip = "Çıktıyı temizle"
        let gap = NSView()
        gap.setContentHuggingPriority(.init(1), for: .horizontal)
        let header = NSStackView(views: [tabs, gap, label, arguments, clear])
        header.edgeInsets = NSEdgeInsets(top: 5, left: 10, bottom: 5, right: 10)

        input.placeholderString = "Programa yaz, Enter ile gönder"
        input.setAccessibilityLabel("Programa gönderilecek yazı")
        input.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        input.target = self
        input.action = #selector(sendInput)
        (input.cell as? NSTextFieldCell)?.sendsActionOnEndEditing = false
        let finish = NSButton(title: "Girdiyi Bitir", target: self, action: #selector(finishInput))
        finish.controlSize = .small
        finish.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        finish.toolTip = "Programa başka girdi gelmeyeceğini bildirir; read_line() artık none döner."
        inputRow.setViews([input, finish], in: .leading)
        inputRow.edgeInsets = NSEdgeInsets(top: 5, left: 10, bottom: 6, right: 10)
        inputRow.isHidden = true

        let body = NSView()
        for text in [output, list] {
            text.delegate = self
            let scroll = text.enclosingScrollView!
            scroll.translatesAutoresizingMaskIntoConstraints = false
            body.addSubview(scroll)
            NSLayoutConstraint.activate([
                scroll.topAnchor.constraint(equalTo: body.topAnchor),
                scroll.bottomAnchor.constraint(equalTo: body.bottomAnchor),
                scroll.leadingAnchor.constraint(equalTo: body.leadingAnchor),
                scroll.trailingAnchor.constraint(equalTo: body.trailingAnchor),
            ])
        }
        body.setContentHuggingPriority(.init(1), for: .vertical)
        output.setAccessibilityLabel("Çıktı")
        list.setAccessibilityLabel("Sorunlar")

        let column = NSStackView(views: [Bar(around: header), body, Bar(around: inputRow)])
        column.orientation = .vertical
        column.spacing = 0
        column.alignment = .leading
        column.translatesAutoresizingMaskIntoConstraints = false
        addSubview(column)
        var constraints = [
            column.topAnchor.constraint(equalTo: topAnchor), column.bottomAnchor.constraint(equalTo: bottomAnchor),
            column.leadingAnchor.constraint(equalTo: leadingAnchor), column.trailingAnchor.constraint(equalTo: trailingAnchor),
        ]
        constraints += column.arrangedSubviews.map { $0.widthAnchor.constraint(equalTo: column.widthAnchor) }
        NSLayoutConstraint.activate(constraints)
        show(problems: [])
        select(.output)
        NotificationCenter.default.addObserver(self, selector: #selector(useFont), name: Theme.sizeChanged, object: nil)
    }

    required init?(coder: NSCoder) { nil }

    private static func textView() -> NSTextView {
        let scroll = NSTextView.scrollableTextView()
        let text = scroll.documentView as! NSTextView
        scroll.drawsBackground = true
        scroll.backgroundColor = Theme.panel
        text.backgroundColor = Theme.panel
        text.isEditable = false
        text.isRichText = true
        text.usesFindBar = true
        text.textContainerInset = NSSize(width: 8, height: 8)
        text.linkTextAttributes = [.cursor: NSCursor.pointingHand]
        return text
    }

    // MARK: Tabs

    private(set) var tab = Tab.output

    func select(_ tab: Tab) {
        self.tab = tab
        tabs.selectedSegment = tab.rawValue
        output.enclosingScrollView?.isHidden = tab != .output
        list.enclosingScrollView?.isHidden = tab != .problems
    }

    @objc private func tabChanged() {
        select(Tab(rawValue: tabs.selectedSegment) ?? .output)
    }

    // MARK: Output

    private static let limit = 400_000

    func append(_ text: String, _ style: Style = .output, link: Link? = nil) {
        guard let storage = output.textStorage else { return }
        let atEnd = output.visibleRect.maxY >= output.bounds.maxY - 30
        storage.append(NSAttributedString(string: text, attributes: attributes(style, link: link)))
        if storage.length > Self.limit {
            storage.replaceCharacters(in: NSRange(location: 0, length: storage.length - Self.limit / 2), with: "")
            storage.insert(NSAttributedString(string: "… (önceki çıktı silindi)\n", attributes: attributes(.note)), at: 0)
        }
        if atEnd { output.scrollToEndOfDocument(nil) }
    }

    @objc func clearOutput() {
        output.string = ""
    }

    private func attributes(_ style: Style, link: Link? = nil) -> [NSAttributedString.Key: Any] {
        var color = NSColor.textColor
        switch style {
        case .output: break
        case .error: color = Theme.error
        case .note: color = .secondaryLabelColor
        case .success: color = Theme.success
        }
        var attributes: [NSAttributedString.Key: Any] = [.font: Theme.code(smallerBy: 1), .foregroundColor: color]
        if let link = link { attributes.merge(self.attributes(of: link)) { $1 } }
        return attributes
    }

    private func attributes(of link: Link) -> [NSAttributedString.Key: Any] {
        links.append(link)
        return [
            .link: String(links.count - 1), .foregroundColor: NSColor.linkColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
        ]
    }

    func textView(_ view: NSTextView, clickedOnLink link: Any, at index: Int) -> Bool {
        guard let name = link as? String, let number = Int(name), links.indices.contains(number) else { return false }
        follow(links[number])
        return true
    }

    @objc private func useFont() {
        output.textStorage?.addAttribute(
            .font, value: Theme.code(smallerBy: 1), range: NSRange(location: 0, length: output.textStorage?.length ?? 0)
        )
        show(problems: problems)
    }

    // MARK: Problems

    private(set) var problems: [Problem] = []

    func show(problems: [Problem]) {
        self.problems = problems
        tabs.setLabel(problems.isEmpty ? "Sorunlar" : "Sorunlar (\(problems.count))", forSegment: 1)
        let text = NSMutableAttributedString()
        let size = CGFloat(Theme.size - 1)
        let body = NSFont.systemFont(ofSize: size)
        func add(_ string: String, _ font: NSFont, _ color: NSColor, _ style: NSParagraphStyle, link: Link? = nil) {
            var attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color, .paragraphStyle: style]
            if let link = link { attributes.merge(self.attributes(of: link)) { $1 } }
            text.append(NSAttributedString(string: string, attributes: attributes))
        }
        let first = NSMutableParagraphStyle(), rest = NSMutableParagraphStyle()
        first.headIndent = 16
        first.paragraphSpacingBefore = 6
        rest.headIndent = 16
        rest.firstLineHeadIndent = 16
        if problems.isEmpty {
            add("Sorun yok.", body, .secondaryLabelColor, .default)
        }
        for problem in problems {
            add("●  ", body, problem.isError ? Theme.error : Theme.warning, first)
            if problem.line > 0 {
                let name = problem.file.map { ($0 as NSString).lastPathComponent }
                let place = isOtherFile(problem) ? "\(name ?? ""), satır \(problem.line)" : "Satır \(problem.line)"
                add(place, body, .linkColor, first, link: .place(problem))
                add("  ", body, .labelColor, first)
            }
            add(problem.message.replacingOccurrences(of: "\n", with: "\u{2028}") + "\n", body, .labelColor, first)
            if let hint = problem.fixHint {
                add(hint + "\n", Theme.code(smallerBy: 2), .secondaryLabelColor, rest)
            }
            if let test = problem.suggestedTest {
                add("Bu sonuç doğru: testi ekle", body, .linkColor, rest, link: .addTest(test))
                add("\n", body, .labelColor, rest)
            }
        }
        list.textStorage?.setAttributedString(text)
        list.scrollToBeginningOfDocument(nil)
    }

    /// The file shown above this panel; problems can also be in a file it imports.
    var file = ""

    func isOtherFile(_ problem: Problem) -> Bool {
        problem.file.map { $0 != file } ?? false
    }

    // MARK: Input

    func setRunning(_ running: Bool) {
        if !running, input.currentEditor() != nil { window?.makeFirstResponder(nextResponder) }
        inputRow.isHidden = !running
        inputRow.superview?.isHidden = !running
        input.isEnabled = running
        input.stringValue = ""
    }

    @objc private func sendInput() {
        send(input.stringValue + "\n")
        append(input.stringValue + "\n", .note)
        input.stringValue = ""
    }

    @objc private func finishInput() {
        input.isEnabled = false
        endInput()
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy command: Selector) -> Bool {
        guard control === arguments, command == #selector(NSResponder.insertNewline(_:)) else { return false }
        run()
        return true
    }
}

/// A strip with its own background around some controls.
final class Bar: NSView {
    init(around content: NSView) {
        super.init(frame: .zero)
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        NSLayoutConstraint.activate([
            content.topAnchor.constraint(equalTo: topAnchor), content.bottomAnchor.constraint(equalTo: bottomAnchor),
            content.leadingAnchor.constraint(equalTo: leadingAnchor), content.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
        setContentHuggingPriority(.required, for: .vertical)
    }

    required init?(coder: NSCoder) { nil }

    override func draw(_ dirty: NSRect) {
        Theme.bar.setFill()
        dirty.intersection(bounds).fill()
    }
}
