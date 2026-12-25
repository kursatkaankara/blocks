import AppKit

enum Theme {
    static let keyword = color(0x8A3FBF, 0xC99BF0)
    static let type = color(0x0B7A75, 0x5CCFC4)
    static let function = color(0x2563C9, 0x82B4FF)
    static let string = color(0xB5421F, 0xF0A47A)
    static let escape = color(0x8A5A00, 0xE6C46A)
    static let number = color(0x8A5A00, 0xE6C46A)
    static let comment = color(0x6B7280, 0x8A92A0)

    static let background = color(0xFFFFFF, 0x1E1F24)
    static let currentLine = color(0xF3F4F8, 0x282A31)
    static let panel = color(0xF7F7F9, 0x191A1E)
    static let bar = color(0xEEEFF2, 0x25262C)
    static let error = color(0xC62828, 0xFF7B72)
    static let warning = color(0x9A6700, 0xE3B341)
    static let success = color(0x1A7F37, 0x56D364)

    private static func color(_ light: Int, _ dark: Int) -> NSColor {
        NSColor(name: nil) { appearance in
            let hex = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
            return NSColor(
                srgbRed: CGFloat(hex >> 16 & 0xFF) / 255,
                green: CGFloat(hex >> 8 & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: 1
            )
        }
    }

    static func color(of token: Token) -> NSColor {
        switch token {
        case .keyword: return keyword
        case .type: return type
        case .function: return function
        case .string: return string
        case .escape: return escape
        case .number: return number
        case .comment: return comment
        }
    }

    // MARK: Font

    static let sizes = 9 ... 32
    static let standardSize = 13
    static let sizeChanged = Notification.Name("BlocksEditorFontSizeChanged")

    static var size: Int {
        get {
            let saved = UserDefaults.standard.integer(forKey: "fontSize")
            return sizes.contains(saved) ? saved : standardSize
        }
        set {
            guard sizes.contains(newValue) else { return }
            UserDefaults.standard.set(newValue, forKey: "fontSize")
            NotificationCenter.default.post(name: sizeChanged, object: nil)
        }
    }

    static func code(smallerBy less: Int = 0) -> NSFont {
        .monospacedSystemFont(ofSize: CGFloat(max(size - less, 8)), weight: .regular)
    }
}
