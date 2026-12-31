import SwiftUI

struct GameMode {
    var enabled = false
    var route = GamepadRoute.keys
    var mirror = false
    var showControls = true
}

struct ComputerGamepadStatus: View {
    @ObservedObject var input: GamepadInput

    var body: some View {
        let connected = input.computerConnected
        let icon = Image(systemName: connected ? "gamecontroller.fill" : "gamecontroller")
            .foregroundStyle(connected ? Color.cyan : Color.white)
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                icon
                Text(connected ? L("Computer", "电脑端") : L("No controller", "未检测到手柄"))
                    .font(.caption.weight(.medium)).fixedSize()
            }
            icon
        }
        .padding(.horizontal, 12).frame(height: 40)
        .modifier(SessionGlass())
        .accessibilityElement(children: .ignore)
        .accessibilityIdentifier("computerGamepadStatus")
        .accessibilityLabel(
            connected
                ? L("Computer controller connected", "电脑端手柄已连接")
                : L("No controller detected on the computer", "未检测到电脑端手柄"))
    }
}

struct GameModeSettings: View {
    @Binding var game: GameMode
    @Binding var swapped: Bool
    @Binding var opacity: Double
    let native: Bool
    let monitor: Bool

    var body: some View {
        Section {
            Toggle(
                isOn: Binding(
                    get: { game.enabled },
                    set: { enabled in
                        game = GameMode(enabled: enabled, route: native ? .native : .keys)
                    })
            ) {
                Label(L("Game mode", "游戏模式"), systemImage: "gamecontroller")
            }.accessibilityIdentifier("gameMode")
            if game.enabled {
                if native || monitor {
                    Picker(L("Controller input", "手柄输入"), selection: $game.route) {
                        if native { Text(L("Gamepad", "原生手柄")).tag(GamepadRoute.native) }
                        Text(L("Keyboard mapping", "键盘映射")).tag(GamepadRoute.keys)
                        if monitor { Text(L("Receive only", "仅接收")).tag(GamepadRoute.monitor) }
                    }.accessibilityIdentifier("gamepadRoute")
                }
                if monitor && game.route != .monitor {
                    Toggle(L("Show computer controller input", "显示电脑端手柄输入"), isOn: $game.mirror)
                        .accessibilityIdentifier("mirrorGamepad")
                }
                if game.route == .keys {
                    Text(
                        L(
                            "The controller sends keyboard keys. The left stick sends WASD. The right stick sends arrow keys.",
                            "手柄会发送键盘按键。左摇杆对应 WASD，右摇杆对应方向键。")
                    )
                    .font(.footnote).foregroundStyle(.secondary)
                }
                if monitor && (game.mirror || game.route == .monitor) {
                    Text(
                        L(
                            "Cyan shows the controller connected to the computer. It still controls the game directly.",
                            "青色表示电脑端的手柄输入。该手柄仍直接控制电脑上的游戏。")
                    )
                    .font(.footnote).foregroundStyle(.secondary)
                }
                Toggle(L("Swap sides", "交换手柄左右布局"), isOn: $swapped)
                VStack(alignment: .leading) {
                    Text(L("Controller opacity", "屏幕手柄不透明度"))
                    Slider(value: $opacity, in: 0.35...1, step: 0.05)
                        .accessibilityLabel(L("Controller opacity", "屏幕手柄不透明度"))
                }
            }
        } footer: {
            if game.enabled {
                Text(L("Game mode pauses the automatic keyboard for this session.", "游戏模式下会暂停本次会话的自动键盘。"))
            }
        }
    }
}
