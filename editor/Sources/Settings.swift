import AppKit

final class Settings: NSWindowController {
    static let shared = Settings()

    let agent = NSButton(checkboxWithTitle: "Yapay zekâ ile kodlama", target: nil, action: nil)

    private init() {
        let window = NSWindow(contentRect: .zero, styleMask: [.titled, .closable], backing: .buffered, defer: true)
        window.title = "Ayarlar"
        window.tabbingMode = .disallowed
        super.init(window: window)
        agent.target = self
        agent.action = #selector(agentChanged)

        let text = NSTextField(wrappingLabelWithString: """
        Araç çubuğuna Ajan düğmesini ekler. Düğme, Mac'inde kurulu olan Claude Code'u editörün yanında, dosyanın \
        klasöründe açar. Ne istediğini oraya yazarsın; değişiklikler editörde hemen görünür.

        İlk açılışta Claude hesabınla giriş yapmanı ister. Terminal'de giriş yaptıysan yeniden sormaz. Editör hesap \
        bilgilerini görmez.
        """)
        text.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        text.textColor = .secondaryLabelColor
        text.isSelectable = false
        text.preferredMaxLayoutWidth = 400

        let column = NSStackView(views: [agent, text])
        column.orientation = .vertical
        column.alignment = .leading
        column.spacing = 8
        column.translatesAutoresizingMaskIntoConstraints = false
        let content = NSView()
        content.addSubview(column)
        NSLayoutConstraint.activate([
            text.widthAnchor.constraint(equalToConstant: 400),
            column.topAnchor.constraint(equalTo: content.topAnchor, constant: 20),
            column.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -22),
            column.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 24),
            column.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
        ])
        window.contentView = content
        window.setContentSize(content.fittingSize)
        window.center()
    }

    required init?(coder: NSCoder) { nil }

    override func showWindow(_ sender: Any?) {
        agent.state = Agent.isOn ? .on : .off
        super.showWindow(sender)
    }

    @objc private func agentChanged() {
        Agent.isOn = agent.state == .on
    }
}
