import Combine
import GameController
import UIKit

enum GamepadButton: UInt16, CaseIterable {
    case up = 1
    case down = 2
    case left = 4
    case right = 8
    case menu = 16
    case options = 32
    case l3 = 64
    case r3 = 128
    case lb = 256
    case rb = 512
    case a = 4096
    case b = 8192
    case x = 16384
    case y = 32768

    var label: String {
        switch self {
        case .up: "↑"
        case .down: "↓"
        case .left: "←"
        case .right: "→"
        case .menu: "≡"
        case .options: "⧉"
        default: String(describing: self).uppercased()
        }
    }
    var key: (code: Int, label: String) {
        switch self {
        case .up: (126, "↑")
        case .down: (125, "↓")
        case .left: (123, "←")
        case .right: (124, "→")
        case .menu: (36, "↵")
        case .options: (48, "Tab")
        case .l3: (8, "C")
        case .r3: (9, "V")
        case .lb: (12, "Q")
        case .rb: (15, "R")
        case .a: (49, "␣")
        case .b: (53, "Esc")
        case .x: (14, "E")
        case .y: (3, "F")
        }
    }
}

struct PadState: Equatable {
    var buttons: UInt16 = 0
    var lt: UInt8 = 0
    var rt: UInt8 = 0
    var lx: Int16 = 0
    var ly: Int16 = 0
    var rx: Int16 = 0
    var ry: Int16 = 0

    func pressed(_ key: GamepadButton) -> Bool { buttons & key.rawValue != 0 }
    mutating func press(_ key: GamepadButton) { buttons |= key.rawValue }

    static func axis(_ v: Float) -> Int16 { Int16(clamping: Int((max(-1, min(1, v)) * 32767).rounded())) }
    static func trigger(_ v: Float) -> UInt8 { UInt8(clamping: Int((max(0, min(1, v)) * 255).rounded())) }

    static func read(_ p: GCExtendedGamepad) -> Self {
        var s = Self(
            lt: trigger(p.leftTrigger.value), rt: trigger(p.rightTrigger.value),
            lx: axis(p.leftThumbstick.xAxis.value), ly: axis(p.leftThumbstick.yAxis.value),
            rx: axis(p.rightThumbstick.xAxis.value), ry: axis(p.rightThumbstick.yAxis.value))
        let buttons: [(GamepadButton, GCControllerButtonInput?)] = [
            (.a, p.buttonA), (.b, p.buttonB), (.x, p.buttonX), (.y, p.buttonY),
            (.up, p.dpad.up), (.down, p.dpad.down), (.left, p.dpad.left), (.right, p.dpad.right),
            (.lb, p.leftShoulder), (.rb, p.rightShoulder), (.l3, p.leftThumbstickButton),
            (.r3, p.rightThumbstickButton), (.menu, p.buttonMenu), (.options, p.buttonOptions),
        ]
        for (key, input) in buttons where input?.isPressed == true { s.press(key) }
        return s
    }

    func adding(_ touch: Self) -> Self {
        var s = self
        s.buttons |= touch.buttons
        s.lt = max(lt, touch.lt)
        s.rt = max(rt, touch.rt)
        if touch.lx != 0 || touch.ly != 0 {
            s.lx = touch.lx
            s.ly = touch.ly
        }
        if touch.rx != 0 || touch.ry != 0 {
            s.rx = touch.rx
            s.ry = touch.ry
        }
        return s
    }

    var keys: Set<Int> {
        var codes = Set(GamepadButton.allCases.filter(pressed).map { $0.key.code })
        if lx < -12000 { codes.insert(0) }
        if lx > 12000 { codes.insert(2) }
        if ly < -12000 { codes.insert(1) }
        if ly > 12000 { codes.insert(13) }
        if rx < -12000 { codes.insert(123) }
        if rx > 12000 { codes.insert(124) }
        if ry < -12000 { codes.insert(125) }
        if ry > 12000 { codes.insert(126) }
        if lt >= 30 { codes.insert(6) }
        if rt >= 30 { codes.insert(7) }
        return codes
    }
}

enum GamepadRoute: Hashable { case native, keys, monitor }

struct GamepadConfiguration: Equatable {
    let session: UUID
    let route: GamepadRoute
    let mirror: Bool
}

/// All bridge calls stay on the main actor. A physical controller's callback
/// can send immediately without a SwiftUI render or video frame in between.
@MainActor
final class GamepadInput: ObservableObject {
    @Published private(set) var computerConnected = false
    private(set) var configuration: GamepadConfiguration?
    private(set) var sent = PadState()
    private(set) var mirrored: PadState?
    private var hardware = PadState()
    private var touch = PadState()
    private var controller: GCController?
    private(set) var incoming: GCVirtualController?
    private var connecting = false
    private var connection: Task<Void, Never>?
    private var readTimer: Timer?
    private var observers: [NSObjectProtocol] = []
    private var pending: Task<Void, Never>?
    private var lastSent: CFTimeInterval = 0
    var send: ((PadState?) -> Void)?
    var key: ((Int, Bool) -> Void)?
    var watch: ((Bool) -> Void)?
    var read: (() -> Void)?
    var redraw: (() -> Void)?

    func setConfiguration(_ next: GamepadConfiguration?) {
        guard next != configuration else { return }
        stop()
        guard let next else { return }
        configuration = next
        if next.mirror {
            watch?(true)
            guard configuration == next else { return }
            if read != nil {
                let timer = Timer(timeInterval: 0.004, repeats: true) { [weak self] _ in
                    MainActor.assumeIsolated { self?.read?() }
                }
                readTimer = timer
                RunLoop.main.add(timer, forMode: .common)
            }
        }
        guard configuration == next, next.route != .monitor else { return }
        if next.route == .native { send?(PadState()) }
        guard configuration == next else { return }
        for name in [Notification.Name.GCControllerDidConnect, .GCControllerDidDisconnect] {
            observers.append(
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.selectController() }
                })
        }
        selectController()
    }

    func stop(release: Bool = true) {
        let old = configuration
        configuration = nil
        pending?.cancel()
        pending = nil
        controller?.extendedGamepad?.valueChangedHandler = nil
        controller = nil
        for token in observers { NotificationCenter.default.removeObserver(token) }
        observers.removeAll()
        readTimer?.invalidate()
        readTimer = nil
        disconnectIncoming()
        let held = sent
        sent = PadState()
        hardware = PadState()
        touch = PadState()
        mirrored = nil
        if computerConnected { computerConnected = false }
        if release, let old {
            if old.route == .native { send?(nil) }
            if old.route == .keys { for code in held.keys { key?(code, false) } }
            if old.mirror { watch?(false) }
        }
        redraw?()
    }

    private func selectController() {
        guard let configuration, configuration.route != .monitor, !connecting else { return }
        let connected = GCController.controllers().filter {
            $0.extendedGamepad != nil && !$0.isSnapshot && $0 !== incoming?.controller
        }
        if let controller, connected.contains(where: { $0 === controller }) { return }
        bind(connected.first)
    }

    func bind(_ device: GCController?) {
        controller?.extendedGamepad?.valueChangedHandler = nil
        controller = device
        hardware = PadState()
        submit()
        guard let gamepad = device?.extendedGamepad else { return }
        device?.handlerQueue = .main
        gamepad.valueChangedHandler = { [weak self] pad, _ in
            MainActor.assumeIsolated {
                guard let self, self.controller?.extendedGamepad === pad else { return }
                self.hardware = PadState.read(pad)
                self.submit()
            }
        }
        hardware = PadState.read(gamepad)
        submit()
    }

    func receive(_ state: PadState?) {
        guard configuration?.mirror == true, state != mirrored else { return }
        if (state != nil) != computerConnected { computerConnected = state != nil }
        mirrored = state
        if let state {
            if incoming == nil {
                connectIncoming()
            } else if !connecting, incoming?.controller != nil {
                incoming?.apply(state)
            }
        } else {
            disconnectIncoming()
            selectController()
        }
        redraw?()
    }

    // iOS presents this controller inside Removent only. Never bind it as
    // the outgoing device, including during the asynchronous connect callback.
    private func connectIncoming() {
        let config = GCVirtualController.Configuration()
        config.isHidden = true
        config.elements = [
            GCInputButtonA, GCInputButtonB, GCInputButtonX, GCInputButtonY,
            GCInputLeftShoulder, GCInputRightShoulder, GCInputLeftTrigger, GCInputRightTrigger,
            GCInputLeftThumbstick, GCInputRightThumbstick,
        ]
        let device = GCVirtualController(configuration: config)
        incoming = device
        connecting = true
        connection = Task { @MainActor [weak self] in
            guard !Task.isCancelled else { return }
            do { try await device.connect() } catch {
                // Keep the full on-screen report if iOS refuses a virtual device.
                guard let self, self.incoming === device else { return }
                self.connecting = false
                self.selectController()
                return
            }
            guard let self, self.incoming === device, let state = self.mirrored else {
                device.disconnect()
                return
            }
            self.connecting = false
            device.apply(state)
            self.selectController()
        }
    }

    private func disconnectIncoming() {
        connection?.cancel()
        connection = nil
        if !connecting, incoming?.controller != nil {
            incoming?.apply(PadState())
            incoming?.disconnect()
        }
        incoming = nil
        connecting = false
    }

    func updateTouch(_ state: PadState) {
        guard let configuration, configuration.route != .monitor else { return }
        touch = state
        submit()
    }

    private func submit() {
        guard let config = configuration else { return }
        let state = hardware.adding(touch)
        guard state != sent else { return }
        if config.route == .keys {
            let before = sent.keys
            let after = state.keys
            sent = state
            for code in before.subtracting(after) { key?(code, false) }
            for code in after.subtracting(before) { key?(code, true) }
        } else if config.route == .native {
            // Bound stick traffic to 240 Hz, but never defer a button edge,
            // trigger press/release or return to center.
            let interval = 1.0 / 240
            let elapsed = CACurrentMediaTime() - lastSent
            if elapsed < interval && state.buttons == sent.buttons && (state.lt >= 30) == (sent.lt >= 30)
                && (state.rt >= 30) == (sent.rt >= 30) && (state.lt == 0) == (sent.lt == 0)
                && (state.rt == 0) == (sent.rt == 0)
                && (state.lx == 0 && state.ly == 0) == (sent.lx == 0 && sent.ly == 0)
                && (state.rx == 0 && state.ry == 0) == (sent.rx == 0 && sent.ry == 0)
            {
                if pending == nil {
                    pending = Task { @MainActor [weak self] in
                        do { try await Task.sleep(for: .seconds(interval - elapsed)) } catch { return }
                        guard !Task.isCancelled, let self else { return }
                        self.pending = nil
                        self.submit()
                    }
                }
                return
            }
            lastSent = CACurrentMediaTime()
            sent = state
            send?(state)
        }
        redraw?()
    }
}

extension GCVirtualController {
    // The system profile allows either a D-pad or a left stick. The custom
    // overlay always retains both, plus L3/R3 and the menu buttons.
    fileprivate func apply(_ pad: PadState) {
        for (key, element) in [
            (GamepadButton.a, GCInputButtonA), (.b, GCInputButtonB),
            (.x, GCInputButtonX), (.y, GCInputButtonY),
            (.lb, GCInputLeftShoulder), (.rb, GCInputRightShoulder),
        ] {
            setValue(pad.pressed(key) ? 1 : 0, forButtonElement: element)
        }
        setValue(CGFloat(pad.lt) / 255, forButtonElement: GCInputLeftTrigger)
        setValue(CGFloat(pad.rt) / 255, forButtonElement: GCInputRightTrigger)
        setPosition(
            CGPoint(x: CGFloat(pad.lx) / 32767, y: CGFloat(pad.ly) / 32767),
            forDirectionPadElement: GCInputLeftThumbstick)
        setPosition(
            CGPoint(x: CGFloat(pad.rx) / 32767, y: CGFloat(pad.ry) / 32767),
            forDirectionPadElement: GCInputRightThumbstick)
    }
}
