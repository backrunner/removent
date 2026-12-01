import UIKit

/// Multi-touch surface that forwards up to 10 simultaneous finger contacts to a
/// `MOBILE_HOST` device without waiting on local scroll/pinch gesture recognizers.
@MainActor
final class NativeTouchOverlay: UIView {
    weak var model: ControllerModel?
    weak var imageView: UIView?
    private var activeIDs: [ObjectIdentifier: UInt32] = [:]

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        backgroundColor = .clear
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func cancelActiveTouches() {
        guard !activeIDs.isEmpty else { return }
        let points = activeIDs.values.sorted().map { id in
            ["id": Int(id), "x_norm": 0, "y_norm": 0, "pressure": 0]
        }
        activeIDs.removeAll()
        model?.sendTouch(phase: "cancel", points: points)
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        var added = false
        for touch in touches where activeIDs.count < 10 {
            let key = ObjectIdentifier(touch)
            if activeIDs[key] == nil, pointPayload(touch, clamp: false, pressure: 255) != nil {
                activeIDs[key] = allocateID()
                added = true
            }
        }
        guard added else { return }
        let allTouches = event?.allTouches ?? touches
        let payload = allTouches.compactMap { touch -> [String: Any]? in
            guard activeIDs[ObjectIdentifier(touch)] != nil else { return nil }
            return pointPayload(touch, clamp: true, pressure: 255)
        }
        if !payload.isEmpty {
            model?.sendTouch(phase: "down", points: payload)
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        let source = event?.allTouches ?? touches
        let payload = source.compactMap { touch -> [String: Any]? in
            guard activeIDs[ObjectIdentifier(touch)] != nil else { return nil }
            return pointPayload(touch, clamp: true, pressure: 255)
        }
        if !payload.isEmpty {
            model?.sendTouch(phase: "move", points: payload)
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        let lifted = touches.compactMap { touch -> [String: Any]? in
            let key = ObjectIdentifier(touch)
            guard activeIDs[key] != nil else { return nil }
            return pointPayload(touch, clamp: true, pressure: 0)
        }
        for touch in touches {
            activeIDs.removeValue(forKey: ObjectIdentifier(touch))
        }
        if !lifted.isEmpty {
            model?.sendTouch(phase: "up", points: lifted)
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        let cancelled = touches.compactMap { touch -> [String: Any]? in
            let key = ObjectIdentifier(touch)
            guard activeIDs[key] != nil else { return nil }
            return pointPayload(touch, clamp: true, pressure: 0)
        }
        for touch in touches {
            activeIDs.removeValue(forKey: ObjectIdentifier(touch))
        }
        if !cancelled.isEmpty {
            model?.sendTouch(phase: "cancel", points: cancelled)
        }
    }

    private func allocateID() -> UInt32 {
        let used = Set(activeIDs.values)
        for candidate in UInt32(0)..<10 where !used.contains(candidate) {
            return candidate
        }
        return UInt32(activeIDs.count)
    }

    private func pointPayload(_ touch: UITouch, clamp: Bool, pressure: Int) -> [String: Any]? {
        guard let imageView, imageView.bounds.width > 0, imageView.bounds.height > 0 else {
            return nil
        }
        let loc = touch.location(in: imageView)
        if !clamp && !imageView.bounds.contains(loc) {
            return nil
        }
        let maxX = max(1, imageView.bounds.width)
        let maxY = max(1, imageView.bounds.height)
        let nx = Int((min(max(0, loc.x / maxX), 1) * 65535.0).rounded())
        let ny = Int((min(max(0, loc.y / maxY), 1) * 65535.0).rounded())
        let id = activeIDs[ObjectIdentifier(touch)] ?? 0
        let force: Int
        if pressure == 0 {
            force = 0
        } else if touch.maximumPossibleForce > 0 {
            force = min(255, max(1, Int((touch.force / touch.maximumPossibleForce * 255.0).rounded())))
        } else {
            force = pressure
        }
        return ["id": Int(id), "x_norm": nx, "y_norm": ny, "pressure": force]
    }
}
