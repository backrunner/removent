import Foundation

extension ControllerModel {
    func input(_ event: [String:Any]) {
        guard ready && !recovering else { return }
        do { try call(["op":"input", "generation":generation, "event":event]) }
        catch { self.error = error.localizedDescription; disconnect(dismiss:false) }
    }
    func text(_ text: String) {
        // Bound the cross-language input queue. IME commits are usually short.
        if text.unicodeScalars.count > 64 {
            error = L("Use clipboard to send longer text.", "请通过剪贴板发送较长文本。")
        } else { input(["kind":"text", "text":text]) }
    }
    func key(_ code: Int, modifiers: Int = 0) {
        input(["kind":"key", "code":code, "modifiers":modifiers, "down":true])
        input(["kind":"key", "code":code, "modifiers":0, "down":false])
    }
    func sendTouch(phase: String, points: [[String: Any]]) {
        input(["kind": "touch", "phase": phase, "points": points])
    }
    func sendSystemAction(_ action: MobileSystemAction) {
        input(["kind": "system_action", "action": action.rawValue])
    }

    func refresh() {
        do { try call(["op":"keyframe", "generation":generation]) }
        catch { self.error = error.localizedDescription }
    }
    func watchTextInput(_ enabled: Bool) {
        guard textFocusSession != nil else { return }
        _ = try? call(["op": "watch_text_input", "generation": generation, "enabled": enabled])
    }

    func configureGamepad(_ config: GamepadConfiguration?) {
        guard let config, config.session == gamepadSession, ready, !recovering, !isBackgrounded else {
            gameInput.stop()
            return
        }
        gameInput.send = { [weak self] state in
            guard let self, let handle = self.handle else {return}
            let sent: Bool
            if let s = state {
                var report = RMGamepad(buttons: s.buttons, left_trigger: s.lt, right_trigger: s.rt,
                                       lx: s.lx, ly: s.ly, rx: s.rx, ry: s.ry)
                sent = rm_gamepad_send(handle, self.generation, &report)
            } else { sent = rm_gamepad_send(handle, self.generation, nil) }
            if !sent {self.gameInputFailed()}
        }
        gameInput.key = { [weak self] code, down in
            self?.input(["kind":"key","code":code,"modifiers":0,"down":down])
        }
        gameInput.watch = { [weak self] enabled in
            guard let self, let handle = self.handle else {return}
            if !rm_gamepad_watch(handle, self.generation, enabled) {self.gameInputFailed()}
        }
        gameInput.read = { [weak self] in self?.readGamepad() }
        gameInput.setConfiguration(config)
    }

    private func gameInputFailed() {
        guard ready, !recovering else {return}
        error = L("Controller disconnected. Reconnect to resume.", "手柄连接已中断，请重新连接。")
        disconnect(dismiss: false)
    }

    private func readGamepad() {
        guard let handle, !isBackgrounded, gameInput.configuration?.mirror == true else { return }
        for _ in 0..<32 {
            var p = RMGamepad()
            switch rm_gamepad_read(handle, generation, &p) {
            case 1: gameInput.receive(PadState(buttons: p.buttons, lt: p.left_trigger, rt: p.right_trigger,
                                               lx: p.lx, ly: p.ly, rx: p.rx, ry: p.ry))
            case -1: gameInput.receive(nil)
            default: return
            }
        }
    }
}
