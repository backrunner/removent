import UIKit

/// Multi-touch surface that forwards up to 10 simultaneous finger contacts to a
/// `MOBILE_HOST` device without waiting on local scroll/pinch gesture recognizers.
@MainActor
final class NativeTouchOverlay: UIView {
    weak var model: ControllerModel?
    weak var imageView: UIView?
    var onTap: ((CGPoint) -> Void)?
    private var tapStart: CGPoint?
    private var activeIDs: [ObjectIdentifier: UInt32] = [:]

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        backgroundColor = .clear
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func cancelActiveTouches() {
        tapStart = nil
        guard !activeIDs.isEmpty else { return }
        activeIDs.removeAll()
        // Cancel the entire contact stream at the host's last known positions.
        model?.sendTouch(phase: "cancel", points: [])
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
        tapStart = added && activeIDs.count == 1 && touches.count == 1 ? touches.first?.location(in: self) : nil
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
        if let start = tapStart, let point = touches.first?.location(in: self),
           hypot(point.x - start.x, point.y - start.y) > 10 { tapStart = nil }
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
            if let start = tapStart, let end = touches.first?.location(in: self),
               hypot(end.x - start.x, end.y - start.y) <= 10, activeIDs.isEmpty, let point = lifted.first,
               let x = point["x_norm"] as? Int, let y = point["y_norm"] as? Int {
                onTap?(CGPoint(x: CGFloat(x) / 65535, y: CGFloat(y) / 65535))
            }
            tapStart = nil
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        cancelActiveTouches()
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
