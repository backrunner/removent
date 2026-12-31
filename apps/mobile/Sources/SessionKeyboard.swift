import SwiftUI

/// A missing/malformed observation must not be interpreted as loss of focus.
enum RemoteTextFocus: Equatable {
    case inactive
    case active(CGRect)

    init?(bounds: Any?) {
        if bounds is NSNull { self = .inactive; return }
        guard let values = bounds as? [Int], values.count == 4,
              values.allSatisfy({ (0...65535).contains($0) }),
              values[0] < values[2], values[1] < values[3] else { return nil }
        let edges = values.map { CGFloat($0) / 65535 }
        self = .active(CGRect(x: edges[0], y: edges[1],
                              width: edges[2] - edges[0], height: edges[3] - edges[1]))
    }
}

enum SessionKeyboard {
    case hidden, manual, automatic, dismissed

    var visible: Bool { self == .manual || self == .automatic }

    func needsTextFocus(automatic: Bool, keepVisible: Bool) -> Bool {
        automatic || (visible && keepVisible)
    }

    mutating func automaticChanged() {
        // Closing the menu must not bring an automatically opened keyboard
        // back as a manually pinned one. Keep explicit manual opens intact.
        if self != .manual { self = .hidden }
    }

    mutating func userDismissed() {
        self = .dismissed
    }

    mutating func selectedTarget() {
        if self == .dismissed { self = .hidden }
    }

    mutating func focusChanged(_ focus: RemoteTextFocus) {
        switch focus {
        case .active:
            if self == .hidden { self = .automatic }
        case .inactive:
            if self != .manual { self = .hidden }
        }
    }
}

struct SessionKeyboardSettings: View {
    var supported = true
    @AppStorage("automaticRemoteKeyboard") private var automatic = false
    @AppStorage("keepRemoteInputVisible") private var keepVisible = true
    @Environment(\.dynamicTypeSize) private var typeSize

    private var detail: String {
        if !supported {
            return L("This connection can't report text focus. Tap the keyboard button to type.",
                     "此连接无法检测输入框，请轻点键盘按钮开始输入。")
        }
        return L("On supported Macs, show the keyboard when you select a text field and hide it when you leave.",
                 "连接支持此功能的 Mac 时，选中输入框后展开键盘，离开后收起。")
    }

    var body: some View {
        Toggle(isOn: supported ? $automatic : .constant(false)) {
            label(L("Automatic keyboard", "自动开合键盘"), icon: "keyboard", detail: detail)
        }
        .disabled(!supported)
        .accessibilityIdentifier("automaticRemoteKeyboard")
        Toggle(isOn: $keepVisible) {
            label(L("Keep input visible", "保持输入框可见"), icon: "viewfinder",
                  detail: L("Move the view to keep the field or last tap above the keyboard.",
                            "键盘展开时调整画面，尽量让输入框或上次点按的位置保持可见。"))
        }
        .accessibilityIdentifier("keepRemoteInputVisible")
    }

    private func label(_ title: String, icon: String, detail: String) -> some View {
        HStack(spacing: 12) {
            if !typeSize.isAccessibilitySize {
                Image(systemName: icon).foregroundStyle(.tint)
                    .frame(width: 24).accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                Text(detail).font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
            }
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}
