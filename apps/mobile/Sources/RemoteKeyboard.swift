import UIKit

/// A session-only input view. No globe, dictation, prediction or local text buffer.
@MainActor
final class EnglishKeyboardView: UIInputView {
    private weak var receiver: RemoteKeyboard?
    private let rows = UIStackView()
    fileprivate private(set) var page: Int
    fileprivate private(set) var uppercase: Bool
    let preferredHeight: CGFloat

    init(receiver: RemoteKeyboard, height: CGFloat, page: Int = 0, uppercase: Bool = false) {
        self.receiver = receiver
        self.page = page
        self.uppercase = uppercase
        preferredHeight = height
        super.init(frame: CGRect(x: 0, y: 0, width: 0, height: height), inputViewStyle: .keyboard)
        allowsSelfSizing = true
        let sizing = heightAnchor.constraint(equalToConstant: height)
        sizing.priority = UILayoutPriority(999)
        sizing.isActive = true
        accessibilityIdentifier = "englishRemoteKeyboard"
        rows.axis = .vertical; rows.spacing = height < 220 ? 4 : 6; rows.distribution = .fillEqually
        rows.translatesAutoresizingMaskIntoConstraints = false
        addSubview(rows)
        NSLayoutConstraint.activate([
            rows.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            rows.bottomAnchor.constraint(equalTo: safeAreaLayoutGuide.bottomAnchor, constant: -8),
            rows.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor, constant: 8),
            rows.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -8)
        ])
        rebuild()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var intrinsicContentSize: CGSize {
        CGSize(width: UIView.noIntrinsicMetric, height: preferredHeight)
    }

    private func button(_ title: String, id: String? = nil, label: String? = nil, action: @escaping () -> Void) -> UIButton {
        var config = UIButton.Configuration.filled()
        config.title = title; config.baseForegroundColor = .label
        // Like a system keyboard, key labels must fit the fixed-height rows.
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var result = attributes
            result.font = .systemFont(ofSize: 20)
            return result
        }
        config.titleLineBreakMode = .byClipping
        config.baseBackgroundColor = .secondarySystemGroupedBackground
        config.cornerStyle = .medium
        let button = UIButton(configuration: config, primaryAction: UIAction(title: title) { _ in action() })
        button.titleLabel?.adjustsFontSizeToFitWidth = true
        button.titleLabel?.minimumScaleFactor = 0.6
        button.accessibilityIdentifier = id ?? "remoteKey-\(title)"
        button.accessibilityLabel = label ?? title
        return button
    }
    private func row() -> UIStackView {
        let row = UIStackView(); row.spacing = 5; row.distribution = .fillEqually
        rows.addArrangedSubview(row); return row
    }
    private func addCharacters(_ text: String, to row: UIStackView) {
        for char in text {
            let value = String(char)
            row.addArrangedSubview(button(value) { [weak self] in self?.receiver?.insertText(value) })
        }
    }
    private func rebuild() {
        for view in rows.arrangedSubviews { rows.removeArrangedSubview(view); view.removeFromSuperview() }
        let layouts = page == 0 ? ["qwertyuiop", "asdfghjkl", "zxcvbnm"] :
            page == 1 ? ["1234567890", "-/:;()$&@\"", ".,?!'"] :
            ["[]{}#%^*+=", "_\\|~<>`:\"", ".,?!'"]
        addCharacters(page == 0 && uppercase ? layouts[0].uppercased() : layouts[0], to: row())
        addCharacters(page == 0 && uppercase ? layouts[1].uppercased() : layouts[1], to: row())
        let third = row()
        let shift = button(page == 0 ? "⇧" : page == 1 ? "#+=" : "123", id: "remoteShift", label: page == 0 ? L("Shift", "Shift 键") : L("Symbols", "符号")) { [weak self] in
            guard let self else { return }
            if self.page == 0 { self.uppercase.toggle() } else { self.page = self.page == 1 ? 2 : 1 }
            self.rebuild()
        }
        if page == 0 && uppercase {
            shift.configuration?.baseBackgroundColor = .systemBlue
            shift.configuration?.baseForegroundColor = .white
            shift.accessibilityTraits.insert(.selected)
        }
        third.addArrangedSubview(shift)
        addCharacters(page == 0 && uppercase ? layouts[2].uppercased() : layouts[2], to: third)
        third.addArrangedSubview(button("⌫", id: "remoteBackspace", label: L("Delete", "删除")) { [weak self] in self?.receiver?.deleteBackward() })
        let bottom = row()
        bottom.addArrangedSubview(button(page == 0 ? "123" : "ABC", id: "remoteKeyboardPage") { [weak self] in
            guard let self else { return }; self.page = self.page == 0 ? 1 : 0; self.rebuild()
        })
        let space = button(L("space", "空格"), id: "remoteSpace") { [weak self] in self?.receiver?.insertText(" ") }
        bottom.addArrangedSubview(space)
        bottom.addArrangedSubview(button("↵", id: "remoteReturn", label: L("Return", "回车键")) { [weak self] in self?.receiver?.insertText("\n") })
        bottom.addArrangedSubview(button("⌄", id: "hideRemoteKeyboard", label: L("Hide keyboard", "收起键盘")) { [weak self] in self?.receiver?.dismiss?() })
        bottom.distribution = .fill
        for view in bottom.arrangedSubviews where view !== space { view.widthAnchor.constraint(equalTo: bottom.widthAnchor, multiplier: 0.16).isActive = true }
    }
}

@MainActor
final class RemoteKeyboard: UIView, UIKeyInput {
    var wantsKeyboard = false
    var additionalModifiers = 0
    var sendText: ((String)->Void)?
    var sendKey: ((Int,Int,Bool)->Void)?
    var backspace: (()->Void)?
    var dismiss: (() -> Void)?
    var hasText: Bool { true } // Backspace always targets the remote computer.
    private var preferredHeight: CGFloat = 260
    private lazy var englishKeyboard = EnglishKeyboardView(receiver: self, height: preferredHeight)
    func resize(forWindowHeight height: CGFloat) {
        guard height > 0 else { return }
        let desired = min(260, max(194, (height * 0.40).rounded()))
        guard desired != preferredHeight else { return }
        preferredHeight = desired
        // The system caches the hosted height of a previously shown input view.
        // Replace it when the available height changes, retaining the active keys.
        englishKeyboard = EnglishKeyboardView(receiver: self, height: desired,
                                              page: englishKeyboard.page, uppercase: englishKeyboard.uppercase)
        if isFirstResponder { reloadInputViews() }
    }
    override var inputView: UIView? { englishKeyboard }
    private var pressed: [UIKeyboardHIDUsage:(Int,Int)] = [:]
    override var canBecomeFirstResponder: Bool { wantsKeyboard }
    override init(frame:CGRect) { super.init(frame:frame) }
    required init?(coder:NSCoder) { fatalError("init(coder:) has not been implemented") }
    func insertText(_ text: String) {
        // There is no local text storage or marked-text/IME composition path.
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 10, 13: tapKey(36)
            case 9: tapKey(48)
            case 32...126: sendText?(String(scalar))
            default: break
            }
        }
    }
    func deleteBackward() { backspace?() }
    private func tapKey(_ code: Int) { sendKey?(code, 0, true); sendKey?(code, 0, false) }
    override func pressesBegan(_ presses:Set<UIPress>, with event:UIPressesEvent?) {
        var remaining = Set<UIPress>()
        for press in presses {
            guard let key = press.key else { remaining.insert(press); continue }
            let mods = Self.modifiers(key.modifierFlags)
            let character = Self.englishCharacter(key.keyCode, modifiers: key.modifierFlags)
            let code = Self.special(key.keyCode) ?? (((mods & (4|8|16)) != 0 || additionalModifiers != 0) ? Self.englishCharacter(key.keyCode, modifiers: []).flatMap { $0.unicodeScalars.first }.flatMap(Self.macKey) : nil)
            if let code { pressed[key.keyCode] = (code,mods); sendKey?(code,mods,true) }
            else if let character { insertText(character) }
            else { remaining.insert(press) }
        }
        if !remaining.isEmpty { super.pressesBegan(remaining,with:event) }
    }
    override func pressesEnded(_ presses:Set<UIPress>, with event:UIPressesEvent?) { release(presses,event:event) }
    override func pressesCancelled(_ presses:Set<UIPress>, with event:UIPressesEvent?) { release(presses,event:event) }
    private func release(_ presses:Set<UIPress>,event:UIPressesEvent?) {
        var remaining = Set<UIPress>()
        for press in presses {
            if let key = press.key, let (code,_) = pressed.removeValue(forKey:key.keyCode) { sendKey?(code,Self.modifiers(key.modifierFlags),false) }
            else { remaining.insert(press) }
        }
        if !remaining.isEmpty { super.pressesEnded(remaining,with:event) }
    }
    override func resignFirstResponder() -> Bool {
        for (code,_) in pressed.values { sendKey?(code,0,false) }; pressed.removeAll()
        return super.resignFirstResponder()
    }
    static func modifiers(_ flags:UIKeyModifierFlags) -> Int {
        (flags.contains(.shift) ? 2:0) | (flags.contains(.control) ? 4:0) |
        (flags.contains(.alternate) ? 8:0) | (flags.contains(.command) ? 16:0) |
        (flags.contains(.alphaShift) ? 1:0)
    }
    static func special(_ usage:UIKeyboardHIDUsage) -> Int? {
        switch usage {
        case .keyboardReturnOrEnter:36; case .keyboardEscape:53; case .keyboardDeleteOrBackspace:51
        case .keyboardTab:48; case .keyboardRightArrow:124; case .keyboardLeftArrow:123
        case .keyboardDownArrow:125; case .keyboardUpArrow:126; case .keyboardDeleteForward:117
        case .keyboardHome:115; case .keyboardEnd:119; case .keyboardPageUp:116; case .keyboardPageDown:121
        default:nil
        }
    }
    /// Physical US key positions avoid the device's selected hardware IME too.
    static func englishCharacter(_ usage: UIKeyboardHIDUsage, modifiers: UIKeyModifierFlags) -> String? {
        let value = Int(usage.rawValue)
        let shift = modifiers.contains(.shift)
        if (4...29).contains(value) {
            let uppercase = shift != modifiers.contains(.alphaShift)
            return String(Unicode.Scalar((uppercase ? 65 : 97) + value - 4)!)
        }
        if (30...39).contains(value) {
            return String(Array(shift ? "!@#$%^&*()" : "1234567890")[value - 30])
        }
        let punctuation = [44:(" "," "),45:("-","_"),46:("=","+"),47:("[","{"),48:("]","}"),49:("\\","|"),51:(";",":"),52:("'","\""),53:("`","~"),54:(",","<"),55:(".",">"),56:("/","?")]
        guard let pair = punctuation[value] else { return nil }
        return shift ? pair.1 : pair.0
    }
    static func macKey(for scalar:Unicode.Scalar) -> Int? {
        let keys: [Character:Int] = ["a":0,"s":1,"d":2,"f":3,"h":4,"g":5,"z":6,"x":7,"c":8,"v":9,"b":11,
            "q":12,"w":13,"e":14,"r":15,"y":16,"t":17,"1":18,"2":19,"3":20,"4":21,"6":22,"5":23,
            "=":24,"9":25,"7":26,"-":27,"8":28,"0":29,"]":30,"o":31,"u":32,"[":33,"i":34,"p":35,
            "l":37,"j":38,"'":39,"k":40,";":41,"\\":42,",":43,"/":44,"n":45,"m":46,".":47," ":49,"`":50]
        let characters = Array(String(scalar).lowercased())
        guard characters.count == 1 else { return nil }
        return keys[characters[0]]
    }
    static func macKeyStroke(for scalar: Unicode.Scalar) -> (code: Int, modifiers: Int)? {
        guard scalar.isASCII else { return nil }
        if (65...90).contains(scalar.value), let code = macKey(for: scalar) { return (code, 2) }
        let shifted = Array("~!@#$%^&*()_+{}|:\"<>?")
        let unshifted = Array("`1234567890-=[]\\;',./")
        if let index = shifted.firstIndex(of: Character(String(scalar))),
           let base = String(unshifted[index]).unicodeScalars.first, let code = macKey(for: base) { return (code, 2) }
        return macKey(for: scalar).map { ($0, 0) }
    }
}
