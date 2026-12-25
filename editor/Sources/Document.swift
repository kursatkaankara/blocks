import AppKit

@objc(Document)
final class Document: NSDocument {
    private var text = Language.newFile

    var editor: EditorController? { windowControllers.first as? EditorController }

    override class var autosavesInPlace: Bool { true }

    /// A new document that starts with the given text, such as an example.
    static func open(_ text: String, named name: String) {
        let document = Document()
        document.fileType = NSDocumentController.shared.defaultType
        document.text = text
        document.displayName = name
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        document.showWindows()
    }

    override func makeWindowControllers() {
        addWindowController(EditorController(text: text))
        watch()
    }

    override func prepareSavePanel(_ panel: NSSavePanel) -> Bool {
        panel.isExtensionHidden = false
        return true
    }

    override func data(ofType type: String) throws -> Data {
        Data((editor?.source ?? text).utf8)
    }

    override func read(from data: Data, ofType type: String) throws {
        guard let text = String(data: data, encoding: .utf8) else {
            throw CocoaError(.fileReadInapplicableStringEncoding)
        }
        self.text = text
        if let editor = editor {
            editor.code.load(text)
            undoManager?.removeAllActions()
        }
    }

    // MARK: Changes from outside

    /// Another program, such as an AI agent, may be working on the same file.
    private func watch() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
            guard let self = self, !self.windowControllers.isEmpty else { return }
            self.readIfChangedOutside()
            self.watch()
        }
    }

    private func readIfChangedOutside() {
        guard let url = fileURL, let type = fileType, !isDocumentEdited, !hasUnautosavedChanges,
              let date = try? FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate] as? Date,
              date != fileModificationDate
        else { return }
        if (try? Data(contentsOf: url)) != Data((editor?.source ?? text).utf8) {
            try? revert(toContentsOf: url, ofType: type)
        }
        fileModificationDate = date
    }
}

final class DocumentController: NSDocumentController {
    override func openDocument(
        withContentsOf url: URL, display: Bool, completionHandler done: @escaping (NSDocument?, Bool, Error?) -> Void
    ) {
        super.openDocument(withContentsOf: url, display: display) { document, wasOpen, error in
            // The empty document from the start makes room for the first real one.
            for other in self.documents where document != nil && other !== document {
                if other.fileURL == nil, !other.isDocumentEdited, (other as? Document)?.editor?.source == Language.newFile {
                    other.close()
                }
            }
            done(document, wasOpen, error)
        }
    }
}
