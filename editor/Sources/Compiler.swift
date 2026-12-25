import Foundation

/// The `blocks` program inside the application.
enum Compiler {
    static let url = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/blocks")

    /// Runs to the end and hands over everything it printed.
    @discardableResult
    static func call(
        _ arguments: [String], in folder: URL, input: String? = nil,
        done: @escaping (_ status: Int32, _ output: String, _ errors: String) -> Void
    ) -> Program? {
        var output = "", errors = ""
        return Program.start(arguments, in: folder, input: input, received: { text, isError in
            if isError { errors += text } else { output += text }
        }, done: { status in
            done(status, output, errors)
        })
    }
}

/// A running `blocks` process. The closures are called on the main thread.
final class Program {
    private let process = Process()
    private let input = Pipe()
    private var inputIsOpen = true
    private let writing = DispatchQueue(label: "blocks.input")
    private(set) var wasStopped = false

    /// With `input`, the program reads just that; otherwise it can be sent text while it runs.
    static func start(
        _ arguments: [String], in folder: URL, input: String? = nil,
        received: @escaping (_ text: String, _ isError: Bool) -> Void,
        done: @escaping (_ status: Int32) -> Void
    ) -> Program? {
        let program = Program()
        let output = Pipe(), errors = Pipe()
        let process = program.process
        process.executableURL = Compiler.url
        process.arguments = arguments
        process.currentDirectoryURL = folder
        process.standardInput = program.input
        process.standardOutput = output
        process.standardError = errors

        let finished = DispatchGroup()
        finished.enter()
        process.terminationHandler = { _ in finished.leave() }
        do {
            try process.run()
        } catch {
            received("\(Compiler.url.path): \(error.localizedDescription)\n", true)
            done(-1)
            return nil
        }
        for (pipe, isError) in [(output, false), (errors, true)] {
            finished.enter()
            Thread.detachNewThread {
                read(pipe.fileHandleForReading.fileDescriptor) { text in
                    DispatchQueue.main.sync { received(text, isError) }
                }
                _ = pipe // closes the descriptor when it goes, so it has to live until here
                finished.leave()
            }
        }
        finished.notify(queue: .main) {
            program.endInput()
            done(process.terminationReason == .exit ? process.terminationStatus : -1)
        }
        if let input = input {
            program.send(input)
            program.endInput()
        }
        return program
    }

    private static func read(_ descriptor: Int32, _ received: (String) -> Void) {
        var decoder = Utf8Decoder()
        var buffer = [UInt8](repeating: 0, count: 1 << 16)
        while true {
            let count = Darwin.read(descriptor, &buffer, buffer.count)
            if count < 0 && errno == EINTR { continue }
            guard count > 0 else { break }
            let text = decoder.decode(buffer[..<count])
            if !text.isEmpty { received(text) }
            // Lets a flood of short lines gather, and the window stay responsive.
            usleep(4000)
        }
        let rest = decoder.finish()
        if !rest.isEmpty { received(rest) }
    }

    func send(_ text: String) {
        guard inputIsOpen else { return }
        let handle = input.fileHandleForWriting
        writing.async {
            var bytes = Array(text.utf8)[...]
            while !bytes.isEmpty {
                let count = bytes.withUnsafeBytes { Darwin.write(handle.fileDescriptor, $0.baseAddress, $0.count) }
                if count < 0 && errno == EINTR { continue }
                guard count > 0 else { return } // the program has ended
                bytes = bytes.dropFirst(count)
            }
        }
    }

    func endInput() {
        guard inputIsOpen else { return }
        inputIsOpen = false
        let handle = input.fileHandleForWriting
        writing.async { try? handle.close() }
    }

    func stop() {
        guard process.isRunning else { return }
        wasStopped = true
        process.terminate()
    }
}

/// Output arrives in pieces that may split a letter such as `ş` in two.
struct Utf8Decoder {
    private var pending: [UInt8] = []

    mutating func decode<Bytes: Collection>(_ bytes: Bytes) -> String where Bytes.Element == UInt8 {
        pending += bytes
        var end = pending.count
        // The last letter starts at most three bytes before the end.
        for back in 1 ... 3 where back <= pending.count {
            let byte = pending[pending.count - back]
            if byte & 0xC0 == 0x80 { continue }
            let length = byte >= 0xF0 ? 4 : byte >= 0xE0 ? 3 : byte >= 0xC0 ? 2 : 1
            if length > back { end = pending.count - back }
            break
        }
        let text = String(decoding: pending[..<end], as: UTF8.self)
        pending.removeFirst(end)
        return text
    }

    mutating func finish() -> String {
        defer { pending = [] }
        return String(decoding: pending, as: UTF8.self)
    }
}

/// Splits what was typed as arguments the way a terminal does: spaces separate, quotes keep together.
func splitArguments(_ line: String) -> [String] {
    var arguments: [String] = []
    var current: String?
    var quote: Character?
    for c in line {
        if let open = quote {
            if c == open { quote = nil } else { current?.append(c) }
        } else if "\"'“”".contains(c) {
            quote = c == "“" ? "”" : c
            current = current ?? ""
        } else if c.isWhitespace {
            if let done = current { arguments.append(done) }
            current = nil
        } else {
            current = (current ?? "") + String(c)
        }
    }
    return arguments + (current.map { [$0] } ?? [])
}

// MARK: Reports

struct Problem: Decodable, Equatable {
    var severity: String
    var code: String
    var message: String
    var file: String?
    var line: Int
    var col: Int
    var fixHint: String?
    var autoFix: Bool?

    var isError: Bool { severity == "error" }

    /// The test that a hint offers, ready to be added.
    var suggestedTest: String? {
        guard code == "W_UNPINNED", let hint = fixHint, let start = hint.range(of: "\ntest \"") else { return nil }
        return String(hint[hint.index(after: start.lowerBound)...])
    }

    /// What `blocks run` prints when the program stops with an error.
    static func fromRun(_ text: String) -> Problem? {
        func groups(_ pattern: String) -> [String]? {
            guard let regex = try? NSRegularExpression(pattern: pattern, options: .anchorsMatchLines),
                  let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text))
            else { return nil }
            return (1 ..< match.numberOfRanges).map { (text as NSString).substring(with: match.range(at: $0)) }
        }
        guard let head = groups(#"^runtime error\[(\w+)\](?: \[?in [^\]:]+(?::[^\]:]+)?\]?)?: (.+)$"#),
              let place = groups(#"^ *--> (.+):(\d+):(\d+)$"#),
              let line = Int(place[1]), let column = Int(place[2])
        else { return nil }
        let hint = groups(#"^ *= fix_hint: (.+)$"#)?.first
        return Problem(
            severity: "error", code: head[0], message: head[1], file: place[0], line: line, col: column,
            fixHint: hint, autoFix: nil
        )
    }
}

struct Report: Decodable {
    struct Fix: Decodable {
        var before: String
        var after: String
    }

    var ok: Bool
    var stage: String?
    var errors: [Problem]?
    var warnings: [Problem]?
    var diagnostics: [Problem]?
    var testsPassed: Int?
    var testsFailed: [String]?
    var functionsFuzzed: Int?
    var changesNoticed: String?
    var appliedFixes: [Fix]?
    var text: String?

    var problems: [Problem] { (errors ?? []) + (warnings ?? []) + (diagnostics ?? []) }

    init?(_ json: String) {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        guard let report = try? decoder.decode(Report.self, from: Data(json.utf8)) else { return nil }
        self = report
    }
}
