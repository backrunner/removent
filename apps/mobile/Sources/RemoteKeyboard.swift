import UIKit

/// Native iOS system keyboard bridge for remote desktop sessions.
///
/// Uses the real system keyboard (`UITextField`) with autocorrect and smart
/// substitutions disabled so English keystrokes forward immediately while still
/// supporting native layouts, haptics, iPad floating keyboards, and IME
/// composition (e.g. Chinese Pinyin) before commit.
@MainActor
final class RemoteKeyboard: UITextField, UITextFieldDelegate {
    var wantsKeyboard = false
    var additionalModifiers = 0
    var sendText: ((String) -> Void)?
    var sendKey: ((Int, Int, Bool) -> Void)?
    var backspace: (() -> Void)?
    var dismiss: (() -> Void)?

    private var pressed: [UIKeyboardHIDUsage: (Int, Int)] = [:]
    private var handlingText = false

    override var canBecomeFirstResponder: Bool { wantsKeyboard }

    override init(frame: CGRect) {
        super.init(frame: frame)
        delegate = self
        // Keep the bridge invisible while presenting the real native system keyboard.
        tintColor = .clear
        textColor = .clear
        backgroundColor = .clear
        borderStyle = .none
        keyboardType = .default
        keyboardAppearance = .dark
        returnKeyType = .default
        enablesReturnKeyAutomatically = false
        autocorrectionType = .no
        autocapitalizationType = .none
        spellCheckingType = .no
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        inlinePredictionType = .no
        inputAssistantItem.leadingBarButtonGroups = []
        inputAssistantItem.trailingBarButtonGroups = []
        addTarget(self, action: #selector(editingDidChange), for: .editingChanged)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// Direct programmatic insertion (used by hardware keyboard forwarding and tests).
    override func insertText(_ text: String) {
        // When invoked while active as a system text field with composition, let
        // UIKit update the field and forward via editingDidChange on commit.
        if isFirstResponder && markedTextRange != nil {
            super.insertText(text)
            return
        }
        forwardCommittedText(text)
    }

    override func deleteBackward() {
        // While an IME (such as Pinyin) is composing marked text, let Backspace
        // edit the local composition rather than deleting remote text.
        if markedTextRange != nil {
            super.deleteBackward()
            return
        }
        backspace?()
    }

    @objc private func editingDidChange() {
        guard !handlingText, markedTextRange == nil else { return }
        guard let committed = text, !committed.isEmpty else { return }
        handlingText = true
        text = ""
        handlingText = false
        forwardCommittedText(committed)
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        if markedTextRange != nil {
            return true
        }
        tapKey(36)
        return false
    }

    func textFieldDidEndEditing(_ textField: UITextField) {
        if wantsKeyboard {
            DispatchQueue.main.async { [weak self] in
                guard let self, self.wantsKeyboard, !self.isFirstResponder else { return }
                self.dismiss?()
            }
        }
    }

    private func forwardCommittedText(_ text: String) {
        var buffer = ""
        func flushBuffer() {
            guard !buffer.isEmpty else { return }
            sendText?(buffer)
            buffer.removeAll(keepingCapacity: true)
        }
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 10, 13:
                flushBuffer()
                tapKey(36)
            case 9:
                flushBuffer()
                tapKey(48)
            case 32...126:
                flushBuffer()
                sendText?(String(scalar))
            default:
                if !CharacterSet.controlCharacters.contains(scalar) {
                    buffer.unicodeScalars.append(scalar)
                    if buffer.unicodeScalars.count >= 64 {
                        flushBuffer()
                    }
                }
            }
        }
        flushBuffer()
    }

    private func tapKey(_ code: Int) {
        sendKey?(code, 0, true)
        sendKey?(code, 0, false)
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var remaining = Set<UIPress>()
        for press in presses {
            guard let key = press.key else { remaining.insert(press); continue }
            let mods = Self.modifiers(key.modifierFlags)
            let character = Self.englishCharacter(key.keyCode, modifiers: key.modifierFlags)
            let code = Self.special(key.keyCode) ?? (((mods & (4 | 8 | 16)) != 0 || additionalModifiers != 0)
                ? Self.englishCharacter(key.keyCode, modifiers: []).flatMap { $0.unicodeScalars.first }.flatMap(Self.macKey)
                : nil)
            if let code {
                pressed[key.keyCode] = (code, mods)
                sendKey?(code, mods, true)
            } else if let character {
                forwardCommittedText(character)
            } else {
                remaining.insert(press)
            }
        }
        if !remaining.isEmpty { super.pressesBegan(remaining, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) { release(presses, event: event) }
    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) { release(presses, event: event) }

    private func release(_ presses: Set<UIPress>, event: UIPressesEvent?) {
        var remaining = Set<UIPress>()
        for press in presses {
            if let key = press.key, let (code, _) = pressed.removeValue(forKey: key.keyCode) {
                sendKey?(code, Self.modifiers(key.modifierFlags), false)
            } else {
                remaining.insert(press)
            }
        }
        if !remaining.isEmpty { super.pressesEnded(remaining, with: event) }
    }

    override func resignFirstResponder() -> Bool {
        for (code, _) in pressed.values { sendKey?(code, 0, false) }
        pressed.removeAll()
        if !(text?.isEmpty ?? true) {
            handlingText = true
            text = ""
            handlingText = false
        }
        return super.resignFirstResponder()
    }

    static func modifiers(_ flags: UIKeyModifierFlags) -> Int {
        (flags.contains(.shift) ? 2 : 0) | (flags.contains(.control) ? 4 : 0) |
        (flags.contains(.alternate) ? 8 : 0) | (flags.contains(.command) ? 16 : 0) |
        (flags.contains(.alphaShift) ? 1 : 0)
    }

    static func special(_ usage: UIKeyboardHIDUsage) -> Int? {
        switch usage {
        case .keyboardReturnOrEnter: 36
        case .keyboardEscape: 53
        case .keyboardDeleteOrBackspace: 51
        case .keyboardTab: 48
        case .keyboardRightArrow: 124
        case .keyboardLeftArrow: 123
        case .keyboardDownArrow: 125
        case .keyboardUpArrow: 126
        case .keyboardDeleteForward: 117
        case .keyboardHome: 115
        case .keyboardEnd: 119
        case .keyboardPageUp: 116
        case .keyboardPageDown: 121
        case .keyboardF1: 122
        case .keyboardF2: 120
        case .keyboardF3: 99
        case .keyboardF4: 118
        case .keyboardF5: 96
        case .keyboardF6: 97
        case .keyboardF7: 98
        case .keyboardF8: 100
        case .keyboardF9: 101
        case .keyboardF10: 109
        case .keyboardF11: 103
        case .keyboardF12: 111
        default: nil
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
        let punctuation = [
            44: (" ", " "), 45: ("-", "_"), 46: ("=", "+"), 47: ("[", "{"),
            48: ("]", "}"), 49: ("\\", "|"), 51: (";", ":"), 52: ("'", "\""),
            53: ("`", "~"), 54: (",", "<"), 55: (".", ">"), 56: ("/", "?"),
        ]
        guard let pair = punctuation[value] else { return nil }
        return shift ? pair.1 : pair.0
    }

    static func macKey(for scalar: Unicode.Scalar) -> Int? {
        let keys: [Character: Int] = [
            "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11,
            "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23,
            "=": 24, "9": 25, "7": 26, "-": 27, "8": 28, "0": 29, "]": 30, "o": 31, "u": 32, "[": 33, "i": 34, "p": 35,
            "l": 37, "j": 38, "'": 39, "k": 40, ";": 41, "\\": 42, ",": 43, "/": 44, "n": 45, "m": 46, ".": 47, " ": 49, "`": 50,
        ]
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
