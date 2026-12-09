import UIKit

/// Single UIKit direct-touch gesture recognizer backed by `RemoteTouchArbiter`.
@MainActor
final class RemoteTouchGestureRecognizer: UIGestureRecognizer {
    var zoomMetricsProvider: (() -> (current: CGFloat, min: CGFloat, max: CGFloat))?
    var interactionConfigProvider: (() -> (allowsTapDrag: Bool, allowsDragHandoff: Bool))?
    var onPrepareDragHaptic: (() -> Void)?
    var onActions: (([TouchArbiterAction]) -> Void)?

    private var arbiter = RemoteTouchArbiter()
    private var trackedTouches: [ObjectIdentifier: UITouch] = [:]
    private var longPressWorkItem: DispatchWorkItem?
    private var scheduledLongPressDelay: TimeInterval?
    private var pendingTapWorkItem: DispatchWorkItem?
    private weak var coordinateSpaceView: UIView?

    init(coordinateSpaceView: UIView) {
        self.coordinateSpaceView = coordinateSpaceView
        super.init(target: nil, action: nil)
        allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    func cancelActiveGesture() {
        cancelLongPressTimer()
        cancelPendingTapTimer()
        let actions = arbiter.cancel()
        trackedTouches.removeAll()
        if !actions.isEmpty { onActions?(actions) }
        if state == .began || state == .changed { state = .cancelled }
        else if state == .possible { state = .failed }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesBegan(touches, with: event)
        if let config = interactionConfigProvider?() {
            arbiter.allowsTapDrag = config.allowsTapDrag
            arbiter.allowsDragHandoff = config.allowsDragHandoff
        }
        trackedTouches = trackedTouches.filter { $0.value.phase != .ended && $0.value.phase != .cancelled }
        for touch in touches where touch.type == .direct {
            trackedTouches[ObjectIdentifier(touch)] = touch
        }
        let actions = arbiter.touchesBegan(active: currentSamples(), at: CACurrentMediaTime())
        if arbiter.longPressDelay != nil {
            onPrepareDragHaptic?()
        }
        syncTimers()
        emit(actions)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesMoved(touches, with: event)
        let metrics = zoomMetricsProvider?() ?? (current: 1, min: 1, max: 4)
        let actions = arbiter.touchesMoved(
            active: currentSamples(),
            at: CACurrentMediaTime(),
            zoomScale: metrics.current,
            minZoom: metrics.min,
            maxZoom: metrics.max
        )
        syncTimers()
        emit(actions)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesEnded(touches, with: event)
        for touch in touches { trackedTouches.removeValue(forKey: ObjectIdentifier(touch)) }
        let actions = arbiter.touchesEnded(remaining: currentSamples(), at: CACurrentMediaTime())
        syncTimers()
        emit(actions)
        if trackedTouches.isEmpty {
            if state == .began || state == .changed || !actions.isEmpty { state = .ended }
            else if state == .possible { state = .failed }
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesCancelled(touches, with: event)
        cancelLongPressTimer()
        cancelPendingTapTimer()
        trackedTouches.removeAll()
        let actions = arbiter.cancel()
        if !actions.isEmpty { onActions?(actions) }
        if state == .began || state == .changed { state = .cancelled }
        else if state == .possible { state = .failed }
    }

    override func reset() {
        super.reset()
        cancelLongPressTimer()
        trackedTouches.removeAll()
        arbiter.reset()
        // Keep pendingTapWorkItem alive across UIKit's per-touch reset so a quick
        // second touch can promote a tap into a clean single-click drag.
    }

    private func currentSamples() -> [TouchPointSample] {
        let hostView = coordinateSpaceView ?? view
        return trackedTouches.values
            .filter { $0.phase != .ended && $0.phase != .cancelled }
            .map { TouchPointSample(id: ObjectIdentifier($0), location: $0.location(in: hostView)) }
    }

    private func syncTimers() {
        syncLongPressTimer()
        syncPendingTapTimer()
    }

    private func syncLongPressTimer() {
        if let delay = arbiter.longPressDelay {
            if longPressWorkItem != nil && scheduledLongPressDelay == delay { return }
            cancelLongPressTimer()
            scheduledLongPressDelay = delay
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                self.longPressWorkItem = nil
                self.scheduledLongPressDelay = nil
                let actions = self.arbiter.longPressFired()
                self.syncPendingTapTimer()
                self.emit(actions)
            }
            longPressWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
        } else {
            cancelLongPressTimer()
        }
    }

    private func syncPendingTapTimer() {
        if let delay = arbiter.pendingTapDelay {
            guard pendingTapWorkItem == nil else { return }
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                self.pendingTapWorkItem = nil
                let actions = self.arbiter.pendingTapFired(at: CACurrentMediaTime())
                if !actions.isEmpty { self.onActions?(actions) }
            }
            pendingTapWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
        } else {
            cancelPendingTapTimer()
        }
    }

    private func cancelLongPressTimer() {
        longPressWorkItem?.cancel()
        longPressWorkItem = nil
        scheduledLongPressDelay = nil
    }

    private func cancelPendingTapTimer() {
        pendingTapWorkItem?.cancel()
        pendingTapWorkItem = nil
    }

    private func emit(_ actions: [TouchArbiterAction]) {
        if arbiter.phase != .idle
            && arbiter.phase != .singleUndecided
            && arbiter.phase != .tapDragPending
            && arbiter.phase != .twoUndecided {
            if state == .possible { state = .began }
            else if state == .began || state == .changed { state = .changed }
        }
        if !actions.isEmpty { onActions?(actions) }
    }
}
