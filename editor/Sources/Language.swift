import Foundation

enum Token: Equatable {
    case keyword, type, function, string, escape, number, comment
}

/// What the editor itself knows about Blocks. Everything else comes from the compiler.
enum Language {
    static let keywords: Set<String> = [
        "module", "import", "const", "type", "enum", "fn", "test", "end", "intent", "uses", "require", "ensure",
        "invariant", "let", "mut", "inout", "if", "then", "elif", "else", "while", "for", "in", "match", "case",
        "with", "return", "assert", "break", "continue", "true", "false", "none", "some", "ok", "err", "and", "or",
        "not",
    ]

    static let newFile = """
        fn main() uses io
            println("Merhaba!")
        end

        """

    // MARK: Built-in functions

    /// Name to signature and explanation, as `blocks guide` prints them.
    static var builtins: [String: String] = [:]

    static func readBuiltins(from guide: String) {
        for line in guide.components(separatedBy: "\n") where line.hasPrefix("- `fn ") {
            let name = line.dropFirst(6).prefix { $0.isLetter || $0.isNumber || $0 == "_" }
            builtins[String(name)] = line.dropFirst(3).replacingOccurrences(of: "`: ", with: " — ")
        }
    }

    // MARK: Colours

    /// Strings and comments end with their line, so every line can be coloured by itself.
    static func tokens(in line: String) -> [(range: NSRange, token: Token)] {
        var scanner = Scanner(text: Array(line.utf16))
        scanner.code(untilBrace: false)
        return scanner.found
    }

    private struct Scanner {
        let text: [UInt16]
        var at = 0
        var found: [(range: NSRange, token: Token)] = []

        static func char(_ c: Character) -> UInt16 { c.utf16.first! }

        func peek(_ offset: Int = 0) -> UInt16 {
            at + offset < text.count ? text[at + offset] : 0
        }

        mutating func add(_ start: Int, _ token: Token) {
            if at > start {
                found.append((NSRange(location: start, length: at - start), token))
            }
        }

        mutating func code(untilBrace: Bool) {
            var depth = 0
            var previous = ""
            while at < text.count {
                let start = at
                switch text[at] {
                case Self.char("#") where peek(1) != Self.char("{"):
                    at = text.count
                    add(start, .comment)
                case Self.char("\""):
                    string()
                    previous = ""
                case Self.char("{"):
                    depth += 1
                    at += 1
                case Self.char("}"):
                    if untilBrace && depth == 0 { return }
                    depth -= 1
                    at += 1
                case let c where Self.isDigit(c):
                    // `0..10` is a range, not a float.
                    while Self.isWord(peek()) || (peek() == Self.char(".") && Self.isDigit(peek(1))) {
                        at += 1
                    }
                    add(start, .number)
                case let c where Self.isWord(c):
                    while Self.isWord(peek()) { at += 1 }
                    let word = String(decoding: text[start ..< at], as: UTF16.self)
                    if Language.keywords.contains(word) {
                        add(start, .keyword)
                    } else if word.first!.isUppercase {
                        add(start, .type)
                    } else if previous == "fn" || peek() == Self.char("(") {
                        add(start, .function)
                    }
                    previous = word
                default:
                    at += 1
                }
            }
        }

        mutating func string() {
            var start = at
            at += 1
            while at < text.count {
                switch text[at] {
                case Self.char("\""):
                    at += 1
                    add(start, .string)
                    return
                case Self.char("\\"):
                    add(start, .string)
                    start = at
                    at = min(at + 2, text.count)
                    add(start, .escape)
                    start = at
                case Self.char("$") where peek(1) == Self.char("{"):
                    add(start, .string)
                    start = at
                    at += 2
                    add(start, .escape)
                    code(untilBrace: true)
                    start = at
                    if at < text.count {
                        at += 1
                        add(start, .escape)
                    }
                    start = at
                default:
                    at += 1
                }
            }
            add(start, .string)
        }

        static func isDigit(_ c: UInt16) -> Bool { (48 ... 57).contains(c) }

        static func isWord(_ c: UInt16) -> Bool {
            isDigit(c) || (65 ... 90).contains(c) || (97 ... 122).contains(c) || c == 95
        }
    }

    // MARK: Blocks and indentation

    static let step = 4

    /// The line without its comment and strings, split into words and symbols.
    private static func words(_ line: String) -> [Substring] {
        let text = NSMutableString(string: line)
        for (range, token) in tokens(in: line).reversed() where [.comment, .string, .escape].contains(token) {
            text.replaceCharacters(in: range, with: " ")
        }
        return (text as String).split { $0.isWhitespace }
    }

    /// Does this line start a block that needs an `end` of its own?
    static func opensBlock(_ line: String) -> Bool {
        let words = words(line)
        switch words.first {
        case "fn", "test", "type", "enum", "while", "for":
            return true
        case "if":
            return !words.contains("then")
        default:
            return words.contains("match") && !words.contains("end")
        }
    }

    static func closesBlock(_ line: String) -> Bool {
        words(line).first == "end"
    }

    static func spaces(before line: String) -> Int {
        line.prefix { $0 == " " }.count
    }

    /// The indentation of a new line after `line`.
    static func indentation(after line: String) -> Int {
        let words = words(line)
        let continues = ["else", "elif"].contains(words.first ?? "") && !words.contains("then")
        let opens = opensBlock(line) || continues || words.last == "=>"
            || ["(", "[", "{"].contains(words.last?.last ?? " ")
        return spaces(before: line) + (opens ? step : 0)
    }

    /// Where a line that starts with `word` belongs, given the lines above it.
    static func indentation(of word: String, below lines: [String]) -> Int? {
        var open: [(indent: Int, isMatch: Bool)] = []
        for line in lines {
            if opensBlock(line) {
                open.append((spaces(before: line), words(line).contains("match")))
            } else if closesBlock(line) {
                _ = open.popLast()
            }
        }
        guard let block = open.last else { return nil }
        switch word {
        case "end":
            return block.indent
        case "else", "elif":
            return block.isMatch ? nil : block.indent
        case "case":
            return block.isMatch ? block.indent + step : nil
        default:
            return nil
        }
    }

    /// How many blocks lack their `end`; negative if there are too many of them.
    static func missingEnds(_ text: String) -> Int {
        var open = 0
        for line in text.components(separatedBy: "\n") {
            open += opensBlock(line) ? 1 : closesBlock(line) ? -1 : 0
        }
        return open
    }
}
