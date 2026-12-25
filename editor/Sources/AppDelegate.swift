import AppKit

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private static let site = URL(string: "https://github.com/kursatkaankara/blocks")!
    private var guide = ""
    private var guideWindow: NSWindow?
    private let recent = NSMenu(title: "Son Kullanılanları Aç")

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = mainMenu()
        NSDocumentController.shared.autosavingDelay = 3
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        Compiler.call(["guide"], in: FileManager.default.temporaryDirectory) { [weak self] _, text, _ in
            self?.guide = text
            Language.readBuiltins(from: text)
        }
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    func applicationWillTerminate(_ notification: Notification) {
        for case let document as Document in NSDocumentController.shared.documents {
            document.editor?.stopProgram(nil)
        }
    }

    // MARK: Menus

    private func mainMenu() -> NSMenu {
        let main = NSMenu()
        func add(_ title: String, _ items: [NSMenuItem]) -> NSMenu {
            let menu = NSMenu(title: title)
            items.forEach(menu.addItem)
            let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
            item.submenu = menu
            main.addItem(item)
            return menu
        }
        func item(_ title: String, _ action: Selector?, _ key: String = "", _ modifiers: NSEvent.ModifierFlags = .command) -> NSMenuItem {
            let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
            item.keyEquivalentModifierMask = modifiers
            return item
        }
        func own(_ title: String, _ action: Selector) -> NSMenuItem {
            let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
            item.target = self
            return item
        }
        func submenu(_ menu: NSMenu) -> NSMenuItem {
            let item = NSMenuItem(title: menu.title, action: nil, keyEquivalent: "")
            item.submenu = menu
            return item
        }
        func find(_ title: String, _ action: NSTextFinder.Action, _ key: String, _ modifiers: NSEvent.ModifierFlags = .command) -> NSMenuItem {
            let item = item(title, #selector(NSTextView.performTextFinderAction(_:)), key, modifiers)
            item.tag = action.rawValue
            return item
        }
        let line = NSMenuItem.separator

        _ = add("Blocks Editor", [
            item("Blocks Editor Hakkında", #selector(NSApplication.orderFrontStandardAboutPanel(_:))),
            own("Yeni Sürüm Var mı?", #selector(openReleases)),
            line(),
            own("Ayarlar…", #selector(showSettings)).with(key: ","),
            line(),
            item("Blocks Editor'ü Gizle", #selector(NSApplication.hide(_:)), "h"),
            item("Diğerlerini Gizle", #selector(NSApplication.hideOtherApplications(_:)), "h", [.command, .option]),
            item("Tümünü Göster", #selector(NSApplication.unhideAllApplications(_:))),
            line(),
            item("Blocks Editor'den Çık", #selector(NSApplication.terminate(_:)), "q"),
        ])

        recent.delegate = self
        let examples = NSMenu(title: "Örnekler")
        for url in Self.examples {
            let item = own(url.deletingPathExtension().lastPathComponent, #selector(openExample))
            item.representedObject = url
            examples.addItem(item)
        }
        _ = add("Dosya", [
            item("Yeni", #selector(NSDocumentController.newDocument(_:)), "n"),
            item("Aç…", #selector(NSDocumentController.openDocument(_:)), "o"),
            submenu(recent),
            submenu(examples),
            line(),
            item("Kapat", #selector(NSWindow.performClose(_:)), "w"),
            item("Kaydet", #selector(NSDocument.save(_:)), "s"),
            item("Farklı Kaydet…", #selector(NSDocument.saveAs(_:)), "s", [.command, .shift]),
        ])

        let search = NSMenu(title: "Bul")
        [
            find("Bul…", .showFindInterface, "f"),
            find("Bul ve Değiştir…", .showReplaceInterface, "f", [.command, .option]),
            find("Sonrakini Bul", .nextMatch, "g"),
            find("Öncekini Bul", .previousMatch, "g", [.command, .shift]),
        ].forEach(search.addItem)
        _ = add("Düzen", [
            item("Geri Al", Selector(("undo:")), "z"),
            item("Yinele", Selector(("redo:")), "z", [.command, .shift]),
            line(),
            item("Kes", #selector(NSText.cut(_:)), "x"),
            item("Kopyala", #selector(NSText.copy(_:)), "c"),
            item("Yapıştır", #selector(NSText.paste(_:)), "v"),
            item("Tümünü Seç", #selector(NSText.selectAll(_:)), "a"),
            line(),
            submenu(search),
            item("Satıra Git…", #selector(EditorController.goToLine(_:)), "l"),
            item("Tamamla", #selector(NSTextView.complete(_:)), "\u{1b}", .option),
            item("Yorum Yap / Kaldır", #selector(CodeView.toggleComment(_:)), "/"),
        ])

        _ = add("Görüntü", [
            own("Yazıyı Büyüt", #selector(makeTextLarger)).with(key: "+"),
            own("Yazıyı Küçült", #selector(makeTextSmaller)).with(key: "-"),
            own("Asıl Boyut", #selector(makeTextStandard)).with(key: "0"),
            line(),
            item("Tam Ekran", #selector(NSWindow.toggleFullScreen(_:)), "f", [.command, .control]),
        ])

        _ = add("Program", [
            item("Çalıştır", #selector(EditorController.runProgram(_:)), "r"),
            item("Durdur", #selector(EditorController.stopProgram(_:)), "."),
            line(),
            item("Doğrula", #selector(EditorController.verifyProgram(_:)), "u"),
            item("Onar", #selector(EditorController.fixProgram(_:)), "e", [.command, .shift]),
            item("Biçimlendir", #selector(EditorController.formatProgram(_:)), "f", [.command, .shift]),
            line(),
            item("Derle…", #selector(EditorController.buildProgram(_:)), "b"),
            line(),
            item("Ajanı Aç", #selector(EditorController.openAgent(_:)), "j"),
        ])

        NSApp.windowsMenu = add("Pencere", [
            item("Küçült", #selector(NSWindow.performMiniaturize(_:)), "m"),
            item("Büyüt", #selector(NSWindow.performZoom(_:))),
        ])
        NSApp.helpMenu = add("Yardım", [
            own("Dil Kılavuzu", #selector(showGuide)).with(key: "?"),
            own("Blocks GitHub'da", #selector(openSite)),
        ])
        return main
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        for url in NSDocumentController.shared.recentDocumentURLs {
            let item = NSMenuItem(title: url.lastPathComponent, action: #selector(openRecent), keyEquivalent: "")
            item.target = self
            item.representedObject = url
            item.toolTip = url.path
            menu.addItem(item)
        }
        if menu.items.isEmpty {
            menu.addItem(NSMenuItem(title: "Dosya yok", action: nil, keyEquivalent: ""))
        }
    }

    static var examples: [URL] {
        let folder = Bundle.main.resourceURL?.appendingPathComponent("examples")
        let files = folder.flatMap { try? FileManager.default.contentsOfDirectory(at: $0, includingPropertiesForKeys: nil) }
        return (files ?? []).filter { $0.pathExtension == "blk" }.sorted { $0.path < $1.path }
    }

    @objc private func openRecent(_ sender: NSMenuItem) {
        guard let url = sender.representedObject as? URL else { return }
        NSDocumentController.shared.openDocument(withContentsOf: url, display: true) { _, _, error in
            if let error = error { NSApp.presentError(error) }
        }
    }

    @objc private func openExample(_ sender: NSMenuItem) {
        guard let url = sender.representedObject as? URL, let text = try? String(contentsOf: url, encoding: .utf8) else { return }
        Document.open(text, named: sender.title)
    }

    @objc private func makeTextLarger() { Theme.size += 1 }
    @objc private func makeTextSmaller() { Theme.size -= 1 }
    @objc private func makeTextStandard() { Theme.size = Theme.standardSize }

    @objc func showSettings() { Settings.shared.showWindow(nil) }

    @objc private func openSite() { NSWorkspace.shared.open(Self.site) }

    @objc private func openReleases() {
        NSWorkspace.shared.open(Self.site.appendingPathComponent("releases/latest"))
    }

    @objc func showGuide() {
        if guideWindow == nil {
            let scroll = NSTextView.scrollableTextView()
            let text = scroll.documentView as! NSTextView
            text.isEditable = false
            text.usesFindBar = true
            text.font = Theme.code()
            text.textContainerInset = NSSize(width: 12, height: 12)
            text.string = guide
            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 820, height: 640),
                styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true
            )
            window.title = "Blocks Dil Kılavuzu"
            window.tabbingMode = .disallowed
            window.isReleasedWhenClosed = false
            window.contentView = scroll
            window.center()
            guideWindow = window
        }
        guideWindow?.makeKeyAndOrderFront(nil)
    }
}

private extension NSMenuItem {
    func with(key: String) -> NSMenuItem {
        keyEquivalent = key
        return self
    }
}
