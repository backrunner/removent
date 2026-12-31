import SwiftUI
import UIKit

enum PadControl: Hashable {
    case button(GamepadButton)
    case leftStick, rightStick, lt, rt

    // Use available letterboxing in portrait without shrinking the game.
    static func pictureInsets(in size: CGSize, safe: EdgeInsets, picture: CGSize) -> EdgeInsets {
        guard size.height > size.width, picture.width > 0, picture.height > 0 else { return EdgeInsets() }
        let top = safe.top + 56
        let surface = CGSize(
            width: size.width - safe.leading - safe.trailing - 16,
            height: size.height - top - safe.bottom - 6)
        guard let first = layout(in: surface, swapped: false).values.map(\.minY).min(),
            size.width * picture.height / picture.width <= first - 6
        else { return EdgeInsets() }
        return EdgeInsets(top: top, leading: 0, bottom: size.height - top - first + 6, trailing: 0)
    }

    static func layout(in size: CGSize, swapped: Bool) -> [Self: CGRect] {
        let w = size.width
        let h = size.height
        guard w > 0, h > 0 else { return [:] }
        let wide = w >= 550 && w / h > 1.25
        let d = min(56, wide ? min(w / 13, h / 5) : min(w / 8, h / 8.3))
        var result: [Self: CGRect] = [:]
        func add(_ control: Self, _ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) {
            result[control] = CGRect(
                x: (swapped ? w - x : x) - width / 2, y: y - height / 2, width: width, height: height)
        }
        func diamond(_ x: CGFloat, _ y: CGFloat, _ keys: [GamepadButton]) {
            let offsets: [CGPoint] = [.init(x: 0, y: -1), .init(x: 1, y: 0), .init(x: 0, y: 1), .init(x: -1, y: 0)]
            for (key, delta) in zip(keys, offsets) {
                add(.button(key), x + delta.x * d * (swapped ? -1 : 1), y + delta.y * d, d, d)
            }
        }
        let edge = d * 1.6
        let bottom = h - edge
        let top = min(d * 0.6, h * 0.12)
        let shoulder = wide ? top : bottom - d * 6.05
        let middle = wide ? top : bottom - d * 4.95
        let inner = min(w * 0.36, d * 5)
        let span = d * 1.48
        add(.lt, span / 2, shoulder, span, d)
        add(.button(.lb), span * 1.5 + 4, shoulder, span, d)
        add(.rt, w - span / 2, shoulder, span, d)
        add(.button(.rb), w - span * 1.5 - 4, shoulder, span, d)
        for (index, key) in [GamepadButton.l3, .options, .menu, .r3].enumerated() {
            add(.button(key), w / 2 + (CGFloat(index) - 1.5) * d * 1.15, middle, d, d)
        }
        add(.leftStick, edge, bottom, d * 2.76, d * 2.76)
        add(.rightStick, wide ? w - inner : w - edge, bottom, d * 2.76, d * 2.76)
        let buttonRow = wide ? bottom : bottom - d * 2.94
        diamond(wide ? inner : edge, buttonRow, [.up, .right, .down, .left])
        diamond(w - edge, buttonRow, [.y, .b, .a, .x])
        return result
    }

    var identifier: String {
        switch self {
        case .button(let b): "pad" + String(describing: b).uppercased()
        case .lt: "padLT"
        case .rt: "padRT"
        case .leftStick: "padLeftStick"
        case .rightStick: "padRightStick"
        }
    }

    func title(_ keys: Bool) -> String {
        switch self {
        case .button(let b): keys ? b.key.label : b.label
        case .lt: keys ? "Z" : "LT"
        case .rt: keys ? "X" : "RT"
        case .leftStick: keys ? "WASD" : "L"
        case .rightStick: keys ? "↑↓←→" : "R"
        }
    }

    func value(_ s: PadState) -> CGPoint {
        switch self {
        case .button(let b): CGPoint(x: s.pressed(b) ? 1 : 0, y: 0)
        case .lt: CGPoint(x: CGFloat(s.lt) / 255, y: 0)
        case .rt: CGPoint(x: CGFloat(s.rt) / 255, y: 0)
        case .leftStick: CGPoint(x: CGFloat(s.lx) / 32767, y: -CGFloat(s.ly) / 32767)
        case .rightStick: CGPoint(x: CGFloat(s.rx) / 32767, y: -CGFloat(s.ry) / 32767)
        }
    }

    func apply(_ point: CGPoint, to state: inout PadState) {
        switch self {
        case .button(let b): state.press(b)
        case .lt: state.lt = PadState.trigger(Float(point.x))
        case .rt: state.rt = PadState.trigger(Float(point.x))
        case .leftStick:
            state.lx = PadState.axis(Float(point.x))
            state.ly = PadState.axis(Float(-point.y))
        case .rightStick:
            state.rx = PadState.axis(Float(point.x))
            state.ry = PadState.axis(Float(-point.y))
        }
    }
}

struct GamepadOverlay: UIViewRepresentable {
    let input: GamepadInput
    let route: GamepadRoute
    let swapped: Bool
    func makeUIView(context: Context) -> PadSurface { PadSurface(input: input) }
    func updateUIView(_ view: PadSurface, context: Context) {
        view.configure(route: route, swapped: swapped)
    }
    static func dismantleUIView(_ view: PadSurface, coordinator: ()) { view.cancel() }
}

final class PadSurface: UIView {
    private let input: GamepadInput
    private var controls: [PadControl: PadKey] = [:]
    private var lastSize = CGSize.zero
    private var swapped = false
    private var route: GamepadRoute?

    init(input: GamepadInput) {
        self.input = input
        super.init(frame: .zero)
        backgroundColor = .clear
        isMultipleTouchEnabled = true
        input.redraw = { [weak self] in self?.refresh() }
    }
    required init?(coder: NSCoder) { fatalError() }
    func cancel() {
        for key in controls.values { key.contact = nil }
        input.updateTouch(PadState())
    }
    func configure(route: GamepadRoute, swapped: Bool) {
        guard route != self.route || swapped != self.swapped else { return }
        cancel()
        self.swapped = swapped
        self.route = route
        isUserInteractionEnabled = route != .monitor
        setNeedsLayout()
    }
    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.size != lastSize {
            cancel()
            lastSize = bounds.size
        }
        let layout = PadControl.layout(in: bounds.size, swapped: swapped)
        for (control, frame) in layout {
            let key = controls[control] ?? PadKey(control: control)
            if key.superview == nil {
                controls[control] = key
                key.change = { [weak self] in self?.changed() }
                addSubview(key)
            }
            key.frame = frame
            key.title = control.title(route == .keys)
        }
        refresh()
    }
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let target = super.hitTest(point, with: event)
        return target === self ? nil : target
    }
    private func changed() {
        var next = PadState()
        for (control, key) in controls {
            if let point = key.contact { control.apply(point, to: &next) }
        }
        input.updateTouch(next)
    }
    private func refresh() {
        for (control, key) in controls {
            key.paint(local: control.value(input.sent), remote: input.mirrored.map(control.value))
        }
    }
}

private final class PadKey: UIView {
    let control: PadControl
    var title = "" {
        didSet {
            accessibilityLabel =
                switch control {
                case .leftStick: L("Left stick", "左摇杆")
                case .rightStick: L("Right stick", "右摇杆")
                case .button(.menu): L("Menu", "菜单")
                case .button(.options): L("Options", "选项")
                case .button(.a) where title == "␣": L("Space", "空格")
                default: title
                }
            setNeedsDisplay()
        }
    }
    var change: (() -> Void)?
    var contact: CGPoint?
    private var local = CGPoint.zero
    private var remote: CGPoint?
    private var stick: Bool { control == .leftStick || control == .rightStick }
    init(control: PadControl) {
        self.control = control
        super.init(frame: .zero)
        backgroundColor = .clear
        contentMode = .redraw
        isAccessibilityElement = true
        accessibilityTraits = .button
        accessibilityIdentifier = control.identifier
    }
    required init?(coder: NSCoder) { fatalError() }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { update(touches) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { update(touches) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        contact = nil
        change?()
    }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        contact = nil
        change?()
    }
    override func accessibilityActivate() -> Bool {
        if stick { return false }
        contact = CGPoint(x: 1, y: 0)
        change?()
        contact = nil
        change?()
        return true
    }
    private func update(_ touches: Set<UITouch>) {
        guard let p = touches.first?.location(in: self) else { return }
        if stick {
            let x = p.x - bounds.midX
            let y = p.y - bounds.midY
            let radius = max(1, bounds.width * 0.32)
            let scale = max(radius, hypot(x, y))
            contact = CGPoint(x: x / scale, y: y / scale)
        } else if control == .lt || control == .rt {
            // Press for full travel, slide down to modulate the trigger.
            contact = CGPoint(x: min(1, max(0, 1 - (p.y - bounds.midY) / max(1, bounds.height))), y: 0)
        } else {
            contact = bounds.insetBy(dx: -14, dy: -14).contains(p) ? CGPoint(x: 1, y: 0) : nil
        }
        change?()
    }
    func paint(local: CGPoint, remote: CGPoint?) {
        guard self.local != local || self.remote != remote else { return }
        self.local = local
        self.remote = remote
        let fromHost = remote != nil && remote != .zero
        accessibilityValue = fromHost ? L("Computer", "电脑端") : (local != .zero ? L("Pressed", "已按下") : nil)
        setNeedsDisplay()
    }
    override func draw(_ rect: CGRect) {
        let box = bounds.insetBy(dx: 2, dy: 2)
        let remoteActive = remote != nil && remote != .zero
        let active = remoteActive || local != .zero
        let highlight = remoteActive ? UIColor.systemCyan : UIColor.white
        let pill = UIBezierPath(roundedRect: box, cornerRadius: box.height * 0.50)
        (active && !stick ? highlight : UIColor(white: 0.04, alpha: 0.72)).setFill()
        pill.fill()
        (active ? highlight : UIColor.white.withAlphaComponent(0.65)).setStroke()
        pill.lineWidth = active ? 2 : 1.2
        pill.stroke()
        var center = CGPoint(x: bounds.midX, y: bounds.midY)
        if stick {
            let radius = box.width * 0.218
            func knob(_ position: CGPoint, color: UIColor) -> CGPoint {
                let point = CGPoint(
                    x: bounds.midX + position.x * box.width * 0.28, y: bounds.midY + position.y * box.height * 0.28)
                let circle = UIBezierPath(
                    ovalIn: CGRect(x: point.x - radius, y: point.y - radius, width: radius * 2, height: radius * 2))
                color.setFill()
                circle.fill()
                return point
            }
            center = knob(local, color: UIColor(white: 0.44, alpha: 0.9))
            if let remote, remoteActive { center = knob(remote, color: .systemCyan) }
        }
        let font = UIFont.systemFont(
            ofSize: min(19, box.height * (stick ? 0.15 : 0.42), box.width * 0.83 / CGFloat(max(1, title.count))),
            weight: .semibold)
        let attrs: [NSAttributedString.Key: Any] = [
            .font: font, .foregroundColor: active && (!stick || remoteActive) ? UIColor.black : UIColor.white,
        ]
        let size = (title as NSString).size(withAttributes: attrs)
        (title as NSString).draw(
            at: CGPoint(x: center.x - size.width / 2, y: center.y - size.height / 2), withAttributes: attrs)
    }
}
