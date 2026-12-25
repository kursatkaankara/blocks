import AppKit

/// The text of a program: coloured, indented, with its problems underlined.
final class CodeView: NSTextView, NSTextStorageDelegate {
    private var ownStorage: NSTextStorage? // a text view does not keep its storage alive
    private(set) var lineStarts = [0]
    weak var gutter: Gutter?

    var problems: [Problem] = [] {
        didSet { underlineProblems() }
    }

    convenience init() {
        // TextKit 1 throughout: line numbers and underlines are drawn from its layout manager.
        let storage = NSTextStorage()
        let layout = NSLayoutManager()
        let container = NSTextContainer(size: NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude))
        container.widthTracksTextView = false
        storage.addLayoutManager(layout)
        layout.addTextContainer(container)
        self.init(frame: NSRect(x: 0, y: 0, width: 400, height: 300), textContainer: container)
        ownStorage = storage
        storage.delegate = self

        minSize = .zero
        maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        isVerticallyResizable = true
        isHorizontallyResizable = true
        autoresizingMask = [.width]
        textContainerInset = NSSize(width: 6, height: 8)
        backgroundColor = Theme.background
        insertionPointColor = .controlAccentColor

        isRichText = false
        allowsUndo = true
        usesFindBar = true
        isIncrementalSearchingEnabled = true
        isAutomaticQuoteSubstitutionEnabled = false
        isAutomaticDashSubstitutionEnabled = false
        isAutomaticTextReplacementEnabled = false
        isAutomaticSpellingCorrectionEnabled = false
        isAutomaticTextCompletionEnabled = false
        isAutomaticLinkDetectionEnabled = false
        isAutomaticDataDetectionEnabled = false
        isContinuousSpellCheckingEnabled = false
        isGrammarCheckingEnabled = false
        smartInsertDeleteEnabled = false
        setAccessibilityLabel("Kod")

        useFont()
        NotificationCenter.default.addObserver(self, selector: #selector(useFont), name: Theme.sizeChanged, object: nil)
    }

    // MARK: Text

    var length: Int { textStorage?.length ?? 0 }

    private var text: NSString { (textStorage?.string ?? "") as NSString }

    /// Replaces the text without a way back, as when a file is read.
    func load(_ new: String) {
        guard let storage = textStorage, let edit = Edit(from: storage.string, to: new) else { return }
        storage.replaceCharacters(in: edit.range, with: edit.text)
        delegate?.textDidChange?(Notification(name: NSText.didChangeNotification, object: self))
    }

    /// Replaces the text so that it can be undone; the caret stays where it was in the code.
    func change(to new: String) {
        guard let edit = Edit(from: string, to: new) else { return }
        let caret = selectedRange().location
        let (line, column) = place(of: caret)
        replace(edit.range, with: edit.text)
        setSelectedRange(NSRange(location: caret <= edit.range.location ? caret : location(line: line, column: column), length: 0))
    }

    private func replace(_ range: NSRange, with new: String) {
        guard shouldChangeText(in: range, replacementString: new) else { return }
        textStorage?.replaceCharacters(in: range, with: new)
        didChangeText()
    }

    // MARK: Lines

    /// The line (from 0) that holds the character at `location`.
    func line(at location: Int) -> Int {
        var low = 0, high = lineStarts.count
        while high - low > 1 {
            let middle = (low + high) / 2
            if lineStarts[middle] <= location { low = middle } else { high = middle }
        }
        return low
    }

    /// The range of a line (from 0) without its line break.
    func range(ofLine line: Int) -> NSRange {
        guard line < lineStarts.count else { return NSRange(location: length, length: 0) }
        let end = line + 1 < lineStarts.count ? lineStarts[line + 1] - 1 : length
        return NSRange(location: lineStarts[line], length: end - lineStarts[line])
    }

    /// Line and column as the compiler counts them: from 1, in characters.
    func place(of location: Int) -> (line: Int, column: Int) {
        let line = line(at: location)
        let before = text.substring(with: NSRange(location: lineStarts[line], length: location - lineStarts[line]))
        return (line + 1, before.unicodeScalars.count + 1)
    }

    func location(line: Int, column: Int) -> Int {
        let range = range(ofLine: max(line, 1) - 1)
        let scalars = text.substring(with: range).unicodeScalars.prefix(max(column, 1) - 1)
        return range.location + String(String.UnicodeScalarView(scalars)).utf16.count
    }

    func go(toLine line: Int, column: Int) {
        let target = NSRange(location: location(line: line, column: column), length: 0)
        setSelectedRange(target)
        scrollRangeToVisible(target)
        window?.makeFirstResponder(self)
        showFindIndicator(for: word(at: target.location))
    }

    /// The word at `location`, or everything up to the next space if there is none.
    private func word(at location: Int) -> NSRange {
        let line = range(ofLine: line(at: location))
        let end = line.location + line.length
        guard location < end else {
            // Something is missing at the end of the line: mark its last character.
            return line.length > 0 ? NSRange(location: end - 1, length: 1) : line
        }
        var stop = location
        while stop < end, let c = Unicode.Scalar(text.character(at: stop)), c == "_" || CharacterSet.alphanumerics.contains(c) {
            stop += 1
        }
        if stop == location {
            while stop < end, text.character(at: stop) != 32 { stop += 1 }
        }
        return NSRange(location: location, length: max(stop - location, 1))
    }

    // MARK: Colours

    @objc private func useFont() {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        defaultParagraphStyle = style
        let font = Theme.code()
        self.font = font
        typingAttributes = [.font: font, .foregroundColor: NSColor.textColor, .paragraphStyle: style]
        colour(NSRange(location: 0, length: length))
        gutter?.resize()
        needsDisplay = true
    }

    func textStorage(
        _ storage: NSTextStorage, didProcessEditing edited: NSTextStorageEditActions, range: NSRange, changeInLength: Int
    ) {
        guard edited.contains(.editedCharacters) else { return }
        lineStarts = [0]
        for (i, c) in storage.string.utf16.enumerated() where c == 10 {
            lineStarts.append(i + 1)
        }
        colour(text.lineRange(for: range))
    }

    private func colour(_ range: NSRange) {
        guard let storage = textStorage, range.length > 0 else { return }
        storage.setAttributes(typingAttributesForCode, range: range)
        for line in line(at: range.location) ... line(at: max(range.location, range.location + range.length - 1)) {
            let place = self.range(ofLine: line)
            for (found, token) in Language.tokens(in: text.substring(with: place)) {
                let target = NSRange(location: place.location + found.location, length: found.length)
                storage.addAttribute(.foregroundColor, value: Theme.color(of: token), range: target)
            }
        }
    }

    private var typingAttributesForCode: [NSAttributedString.Key: Any] {
        [
            .font: Theme.code(), .foregroundColor: NSColor.textColor,
            .paragraphStyle: defaultParagraphStyle ?? NSParagraphStyle.default,
        ]
    }

    private func underlineProblems() {
        guard let layout = layoutManager else { return }
        let all = NSRange(location: 0, length: length)
        layout.removeTemporaryAttribute(.underlineStyle, forCharacterRange: all)
        layout.removeTemporaryAttribute(.underlineColor, forCharacterRange: all)
        // Errors last, so that they win over warnings at the same place.
        for problem in problems.sorted(by: { !$0.isError && $1.isError }) where problem.line > 0 && problem.line <= lineStarts.count {
            let range = word(at: location(line: problem.line, column: problem.col))
            let style = NSUnderlineStyle.thick.rawValue | NSUnderlineStyle.patternDot.rawValue
            layout.addTemporaryAttributes([
                .underlineStyle: style, .underlineColor: problem.isError ? Theme.error : Theme.warning,
            ], forCharacterRange: range)
        }
        gutter?.needsDisplay = true
    }

    // MARK: Drawing

    /// Where the line that starts at `location` is drawn, in this view.
    func rect(ofLineAt location: Int) -> NSRect {
        guard let layout = layoutManager, let container = textContainer else { return .zero }
        layout.ensureLayout(for: container)
        var rect = layout.extraLineFragmentRect
        if location < length {
            rect = layout.lineFragmentRect(forGlyphAt: layout.glyphIndexForCharacter(at: location), effectiveRange: nil)
        }
        return rect.offsetBy(dx: textContainerOrigin.x, dy: textContainerOrigin.y)
    }

    override func drawBackground(in dirty: NSRect) {
        super.drawBackground(in: dirty)
        guard selectedRange().length == 0 else { return }
        let line = rect(ofLineAt: lineStarts[line(at: selectedRange().location)])
        Theme.currentLine.setFill()
        NSRect(x: dirty.minX, y: line.minY - 1, width: dirty.width, height: line.height).intersection(dirty).fill()
    }

    override func setSelectedRanges(_ ranges: [NSValue], affinity: NSSelectionAffinity, stillSelecting: Bool) {
        super.setSelectedRanges(ranges, affinity: affinity, stillSelecting: stillSelecting)
        needsDisplay = true
        gutter?.needsDisplay = true
    }

    // MARK: Typing

    override func insertNewline(_ sender: Any?) {
        let caret = selectedRange()
        let line = text.substring(with: range(ofLine: line(at: caret.location)))
        let start = lineStarts[self.line(at: caret.location)]
        let before = (line as NSString).substring(to: caret.location - start)
        let after = (line as NSString).substring(from: caret.location - start)
        let indent = String(repeating: " ", count: Language.indentation(after: before))

        if caret.length == 0, after.allSatisfy({ $0 == " " }), Language.opensBlock(before), Language.missingEnds(string) > 0 {
            let own = String(repeating: " ", count: Language.spaces(before: before))
            replace(NSRange(location: caret.location, length: (after as NSString).length), with: "\n\(indent)\n\(own)end")
            setSelectedRange(NSRange(location: caret.location + 1 + indent.count, length: 0))
        } else {
            // Spaces that would follow the new indentation belong to the old line.
            let spaces = caret.length == 0 ? after.prefix { $0 == " " }.count : 0
            replace(NSRange(location: caret.location, length: caret.length + spaces), with: "\n\(indent)")
        }
        scrollRangeToVisible(selectedRange())
    }

    override func insertText(_ new: Any, replacementRange: NSRange) {
        super.insertText(new, replacementRange: replacementRange)
        guard let typed = new as? String, typed.count == 1, "defe".contains(typed) else { return }
        alignBlockWord()
    }

    /// `end`, `else`, `elif`, and `case` move under the block they belong to once they are typed.
    private func alignBlockWord() {
        let caret = selectedRange().location
        let number = line(at: caret)
        let place = range(ofLine: number)
        let line = text.substring(with: place)
        let word = line.trimmingCharacters(in: .whitespaces)
        guard caret == place.location + place.length, ["end", "else", "elif", "case"].contains(word) else { return }
        let above = (0 ..< number).map { text.substring(with: range(ofLine: $0)) }
        let now = Language.spaces(before: line)
        guard let wanted = Language.indentation(of: word, below: above) else { return }
        if wanted != now {
            replace(NSRange(location: place.location, length: now), with: String(repeating: " ", count: wanted))
        }
        // Whoever types the `end` that is already there means that one.
        guard word == "end", number + 1 < lineStarts.count, Language.missingEnds(string) < 0 else { return }
        let next = range(ofLine: number + 1), here = range(ofLine: number)
        if text.substring(with: next) == text.substring(with: here) {
            replace(NSRange(location: here.location + here.length, length: next.length + 1), with: "")
        }
    }

    override func deleteBackward(_ sender: Any?) {
        let caret = selectedRange()
        let start = lineStarts[line(at: caret.location)]
        let before = text.substring(with: NSRange(location: start, length: caret.location - start))
        guard caret.length == 0, !before.isEmpty, before.allSatisfy({ $0 == " " }) else {
            return super.deleteBackward(sender)
        }
        let count = (before.count - 1) % Language.step + 1
        replace(NSRange(location: caret.location - count, length: count), with: "")
    }

    override func insertTab(_ sender: Any?) {
        let selection = selectedRange()
        if line(at: selection.location) != line(at: selection.location + selection.length) {
            return changeLines { $0.isEmpty ? $0 : String(repeating: " ", count: Language.step) + $0 }
        }
        let column = selection.location - lineStarts[line(at: selection.location)]
        replace(selection, with: String(repeating: " ", count: Language.step - column % Language.step))
    }

    override func insertBacktab(_ sender: Any?) {
        changeLines { String($0.dropFirst(min(Language.spaces(before: $0), Language.step))) }
    }

    @objc func toggleComment(_ sender: Any?) {
        let lines = selectedLines.map { text.substring(with: range(ofLine: $0)) }
        let code = lines.filter { !$0.allSatisfy { $0 == " " } }
        guard !code.isEmpty else { return }
        if code.allSatisfy({ $0.drop { $0 == " " }.hasPrefix("#") && !$0.drop { $0 == " " }.hasPrefix("#{") }) {
            changeLines { line in
                guard let mark = line.firstIndex(of: "#") else { return line }
                let rest = line[line.index(after: mark)...]
                return "\(line[..<mark])\(rest.hasPrefix(" ") ? rest.dropFirst() : rest)"
            }
        } else {
            let indent = code.map(Language.spaces(before:)).min() ?? 0
            changeLines { line in
                line.allSatisfy { $0 == " " } ? line : "\(line.prefix(indent))# \(line.dropFirst(indent))"
            }
        }
    }

    private var selectedLines: ClosedRange<Int> {
        let selection = selectedRange()
        let first = line(at: selection.location)
        var last = line(at: selection.location + selection.length)
        // A selection that ends at the start of a line does not include it.
        if last > first, lineStarts[last] == selection.location + selection.length { last -= 1 }
        return first ... last
    }

    private func changeLines(_ change: (String) -> String) {
        let lines = selectedLines
        let first = range(ofLine: lines.lowerBound), last = range(ofLine: lines.upperBound)
        let all = NSRange(location: first.location, length: last.location + last.length - first.location)
        let old = text.substring(with: all)
        let new = old.components(separatedBy: "\n").map(change).joined(separator: "\n")
        guard new != old else { return }
        let selection = selectedRange()
        replace(all, with: new)
        let grown = (new as NSString).length - all.length
        if lines.count > 1 || selection.length > 0 {
            setSelectedRange(NSRange(location: all.location, length: all.length + grown))
        } else {
            setSelectedRange(NSRange(location: max(all.location, selection.location + grown), length: 0))
        }
    }

    // MARK: Completion

    override var rangeForUserCompletion: NSRange {
        let end = selectedRange().location
        var start = end
        while start > 0, let c = Unicode.Scalar(text.character(at: start - 1)), isNameCharacter(c) { start -= 1 }
        return NSRange(location: start, length: end - start)
    }

    private func isNameCharacter(_ c: Unicode.Scalar) -> Bool {
        c.isASCII && (c == "_" || CharacterSet.alphanumerics.contains(c))
    }

    override func completions(
        forPartialWordRange range: NSRange, indexOfSelectedItem index: UnsafeMutablePointer<Int>
    ) -> [String]? {
        guard range.length > 0 else { return nil }
        let start = text.substring(with: range)
        var names = Language.keywords.union(Language.builtins.keys)
        for name in string.split(whereSeparator: { !$0.unicodeScalars.allSatisfy(isNameCharacter) }) {
            names.insert(String(name))
        }
        names.remove(start)
        return names.filter { $0.hasPrefix(start) && !$0.first!.isNumber }.sorted()
    }

    /// The name under the caret.
    var nameAtCaret: String {
        var range = rangeForUserCompletion
        while range.location + range.length < length,
              let c = Unicode.Scalar(text.character(at: range.location + range.length)), isNameCharacter(c) {
            range.length += 1
        }
        return text.substring(with: range)
    }
}

/// The smallest replacement that turns one text into another.
struct Edit: Equatable {
    var range: NSRange
    var text: String

    init?(from old: String, to new: String) {
        let a = Array(old.utf16), b = Array(new.utf16)
        guard a != b else { return nil }
        let shorter = min(a.count, b.count)
        var start = 0
        while start < shorter, a[start] == b[start] { start += 1 }
        // Never between the two halves of a letter outside the basic plane.
        if start > 0, UTF16.isLeadSurrogate(a[start - 1]) { start -= 1 }
        var same = 0
        while same < shorter - start, a[a.count - 1 - same] == b[b.count - 1 - same] { same += 1 }
        if same > 0, UTF16.isTrailSurrogate(a[a.count - same]) { same -= 1 }
        range = NSRange(location: start, length: a.count - start - same)
        text = String(decoding: b[start ..< b.count - same], as: UTF16.self)
    }
}

/// Line numbers and problem marks to the left of the code.
final class Gutter: NSView, NSViewToolTipOwner {
    private unowned let code: CodeView
    private lazy var width = widthAnchor.constraint(equalToConstant: 44)

    init(for code: CodeView) {
        self.code = code
        super.init(frame: .zero)
        code.gutter = self
        clipsToBounds = true
        width.isActive = true
        resize()
        NotificationCenter.default.addObserver(
            self, selector: #selector(redraw), name: NSView.boundsDidChangeNotification,
            object: code.enclosingScrollView?.contentView
        )
        NotificationCenter.default.addObserver(
            self, selector: #selector(redraw), name: NSView.frameDidChangeNotification,
            object: code.enclosingScrollView?.contentView
        )
        code.enclosingScrollView?.contentView.postsBoundsChangedNotifications = true
        code.enclosingScrollView?.contentView.postsFrameChangedNotifications = true
    }

    required init?(coder: NSCoder) { nil }

    override var isFlipped: Bool { true }

    @objc private func redraw() { needsDisplay = true }

    private var font: NSFont { Theme.code(smallerBy: 2) }

    func resize() {
        let digits = String(repeating: "0", count: max(String(code.lineStarts.count).count, 3))
        width.constant = ceil((digits as NSString).size(withAttributes: [.font: font]).width) + 28
        needsDisplay = true
    }

    override func setFrameSize(_ size: NSSize) {
        super.setFrameSize(size)
        removeAllToolTips()
        addToolTip(bounds, owner: self, userData: nil)
    }

    func view(_ view: NSView, stringForToolTip tag: NSView.ToolTipTag, point: NSPoint, userData: UnsafeMutableRawPointer?) -> String {
        guard let line = line(at: point) else { return "" }
        return code.problems.filter { $0.line == line + 1 }.map(\.message).joined(separator: "\n\n")
    }

    private func line(at point: NSPoint) -> Int? {
        guard let layout = code.layoutManager, let container = code.textContainer else { return nil }
        let y = convert(point, to: code).y - code.textContainerOrigin.y
        if layout.extraLineFragmentRect.height > 0, y >= layout.extraLineFragmentRect.minY {
            return code.lineStarts.count - 1
        }
        guard code.length > 0 else { return nil }
        let glyph = layout.glyphIndex(for: NSPoint(x: 0, y: y), in: container)
        return code.line(at: layout.characterIndexForGlyph(at: glyph))
    }

    override func mouseDown(with event: NSEvent) {
        guard let line = line(at: convert(event.locationInWindow, from: nil)) else { return }
        window?.makeFirstResponder(code)
        code.setSelectedRange(code.range(ofLine: line))
    }

    override func draw(_ dirty: NSRect) {
        Theme.background.setFill()
        bounds.fill()
        guard let layout = code.layoutManager, let container = code.textContainer else { return }
        if let scroll = code.enclosingScrollView, scroll.isFindBarVisible, let bar = scroll.findBarView {
            // The code goes on beneath the find bar, but numbers beside it would look lost.
            let top = convert(bar.bounds, from: bar).maxY
            NSRect(x: 0, y: top, width: bounds.width, height: bounds.height).clip()
        }
        let visible = code.visibleRect.offsetBy(dx: 0, dy: -code.textContainerOrigin.y)
        let glyphs = layout.glyphRange(forBoundingRect: visible, in: container)
        let characters = layout.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        let caretLine = code.line(at: code.selectedRange().location)
        let numbers = font
        let drop = Theme.code().ascender - numbers.ascender

        for line in code.line(at: characters.location) ..< code.lineStarts.count {
            let start = code.lineStarts[line]
            guard start <= characters.location + characters.length else { break }
            let place = convert(code.rect(ofLineAt: start), from: code)
            let here = code.problems.filter { $0.line == line + 1 }
            var color = line == caretLine ? NSColor.labelColor : NSColor.tertiaryLabelColor
            if !here.isEmpty {
                color = here.contains(where: \.isError) ? Theme.error : Theme.warning
                color.setFill()
                let size: CGFloat = 7
                let middle = place.minY + Theme.code().ascender - Theme.code().xHeight / 2
                NSBezierPath(ovalIn: NSRect(x: 7, y: middle - size / 2, width: size, height: size)).fill()
            }
            let number = String(line + 1) as NSString
            let attributes: [NSAttributedString.Key: Any] = [.font: numbers, .foregroundColor: color]
            let width = number.size(withAttributes: attributes).width
            number.draw(at: NSPoint(x: bounds.width - 8 - width, y: place.minY + drop), withAttributes: attributes)
        }
    }
}
