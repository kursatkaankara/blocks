import AppKit

/// Coding with an AI agent: opens Claude Code, as the person has installed it, in a Terminal window
/// beside the editor. It asks for the account itself; the editor never sees it.
enum Agent {
    static let changed = Notification.Name("BlocksEditorAgentChanged")

    static var isOn: Bool {
        get { UserDefaults.standard.bool(forKey: "agent") }
        set {
            UserDefaults.standard.set(newValue, forKey: "agent")
            NotificationCenter.default.post(name: changed, object: nil)
        }
    }

    private static let terminal = "com.apple.Terminal"

    /// For each folder, the file in which the script leaves the number of its process.
    private static var started: [String: URL] = [:]

    /// Opens an agent in the folder of `file`, or shows the one that is already at work there.
    static func open(for file: URL, beside window: NSWindow?) throws {
        let folder = file.deletingLastPathComponent().path
        if let note = started[folder], let text = try? String(contentsOf: note, encoding: .utf8),
           let process = Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)), kill(process, 0) == 0 {
            NSRunningApplication.runningApplications(withBundleIdentifier: terminal).first?
                .activate(options: .activateIgnoringOtherApps)
            return
        }
        let place = FileManager.default.temporaryDirectory.appendingPathComponent("Ajan \(UUID().uuidString)")
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        let note = place.appendingPathComponent("process"), command = place.appendingPathComponent("Ajan.command")
        try script(for: file, note: note, frame: makeRoom(beside: window)).write(to: command, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        started[folder] = note
        guard let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: terminal) else { return }
        NSWorkspace.shared.open([command], withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
    }

    /// The right part of the screen, as Terminal counts it: from below the menu bar. The editor moves out of it.
    private static func makeRoom(beside window: NSWindow?) -> NSRect? {
        guard let window = window, let screen = window.screen, let first = NSScreen.screens.first,
              !window.styleMask.contains(.fullScreen), screen.visibleFrame.width >= 1100
        else { return nil }
        let free = screen.visibleFrame
        let width = max((free.width * 0.4).rounded(), 480)
        var frame = window.frame
        if frame.maxX > free.maxX - width {
            frame.size.width = max(min(frame.width, free.width - width), window.minSize.width)
            frame.origin.x = free.maxX - width - frame.width
            window.setFrame(frame, display: true, animate: true)
        }
        return NSRect(x: free.maxX - width, y: first.frame.maxY - screen.frame.maxY, width: width, height: free.height)
    }

    // MARK: The script

    static func script(for file: URL, note: URL, frame: NSRect?) -> String {
        var move = ""
        if let frame = frame {
            // Terminal takes its place and size from these.
            move = "printf '\\e[3;\(Int(frame.minX));\(Int(frame.minY))t\\e[4;\(Int(frame.height));\(Int(frame.width))t'\n"
        }
        return """
        #!/bin/bash
        # Blocks Editor'ün Ajan düğmesi yazdı.
        rm -f -- "$0"
        \(move)clear
        cd -- \(quoted(file.deletingLastPathComponent().path)) || exit 1
        PATH="$PATH:$HOME/.local/bin:$HOME/.claude/local:/opt/homebrew/bin:/usr/local/bin"
        if ! command -v claude >/dev/null; then
            echo "Claude Code bu Mac'te bulunamadı. Nasıl kurulacağı:"
            echo "https://code.claude.com/docs/en/setup"
            exit 1
        fi
        echo $$ > \(quoted(note.path))
        exec claude --mcp-config \(quoted(server)) \\
            --allowedTools \(harmless.map { "mcp__blocks__" + $0 }.joined(separator: " ")) \\
            --append-system-prompt \(quoted(instructions(for: file)))

        """
    }

    /// Tools that change nothing. For the others, the person's own settings of Claude Code decide whether it asks.
    private static let harmless = ["guide", "map", "inspect", "verify", "audit"]

    /// The compiler inside the application as a server of tools, so that both always agree.
    private static var server: String {
        let blocks: [String: Any] = ["command": Compiler.url.path, "args": ["mcp"]]
        let data = try! JSONSerialization.data(withJSONObject: ["mcpServers": ["blocks": blocks]], options: [.sortedKeys, .withoutEscapingSlashes])
        return String(decoding: data, as: UTF8.self)
    }

    private static func instructions(for file: URL) -> String {
        """
        You were started from Blocks Editor, a small Mac editor for the Blocks language. The person has \
        `\(file.lastPathComponent)` open there, beside this terminal, and sees every change to it as soon as the file \
        is written.

        Write programs in Blocks (`.blk`) unless the person asks for another language. Do not write Blocks from \
        memory: call the `guide` tool of the `blocks` server before you write or change any. Change a file with \
        `patch`, the new code together with its tests; write a new file directly, then use `fix` and `verify`. Follow \
        `next_action` until `ok` is true, and finish with a strict `verify`. Do not get there by weakening contracts \
        or tests. If a warning asks which result is right and the task does not say, ask the person.

        The person runs programs with the editor's Çalıştır button (⌘R), so do not hand them terminal commands for \
        that. They may not be a programmer: answer in their language, briefly and in plain words.
        """
    }

    static func quoted(_ text: String) -> String {
        "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
