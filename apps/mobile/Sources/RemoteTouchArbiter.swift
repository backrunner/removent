import UIKit

struct TouchPointSample: Equatable {
    let id: ObjectIdentifier
    let location: CGPoint
}

enum TouchArbiterAction: Equatable {
    case tap(location: CGPoint)
    case rightTap(location: CGPoint)
    case cursorPanBegan
    case cursorPanChanged(delta: CGPoint, location: CGPoint)
    case cursorPanReverted
    case cursorPanEnded
    case dragBegan(location: CGPoint)
    case dragChanged(delta: CGPoint, location: CGPoint)
    case dragEnded(location: CGPoint)
    case scrollBegan(anchor: CGPoint, delta: CGPoint)
    case scrollChanged(delta: CGPoint)
    case scrollEnded
    case zoomBegan(anchor: CGPoint)
    case zoomChanged(scale: CGFloat, centroid: CGPoint)
    case zoomEnded
    case viewportPanChanged(delta: CGPoint)
    case viewportPanEnded
}

/// Deterministic single-, two-, and three-finger gesture arbiter shared by
/// trackpad (mouse) and direct touch modes.
///
/// Two-finger scrolling and pinch-to-zoom are mutually exclusive once locked:
/// parallel finger motion commits to scrolling without accidental zoom drift,
/// opposing or thumb-anchored radial motion commits to zooming without leaking
/// remote scroll events, and lifting one finger early never jerks the cursor.
struct RemoteTouchArbiter {
    enum Phase: Equatable {
        case idle, singleUndecided, singlePan(committed: Bool), singleDrag
        case twoUndecided, twoScroll, twoZoom, threePan, absorbingLift
    }

    static let longPressDuration: TimeInterval = 0.35
    static let tapMaxDuration: TimeInterval = 0.35
    static let singlePanStartDistance: CGFloat = 6
    static let singlePanStartTravel: CGFloat = 8
    static let singleGraceDuration: TimeInterval = 0.14
    static let singleGraceTravel: CGFloat = 26
    static let twoTapMaxPan: CGFloat = 12
    static let twoTapMaxSpanDelta: CGFloat = 14
    static let zoomMinBaselineSpan: CGFloat = 32

    private(set) var phase: Phase = .idle
    private var sessionStart: TimeInterval = 0
    private var maxTouches = 0

    private var singleTouchID: ObjectIdentifier?
    private var singleStart = CGPoint.zero
    private var singleLast = CGPoint.zero
    private var singleTravel: CGFloat = 0

    private var twoIDA: ObjectIdentifier?
    private var twoIDB: ObjectIdentifier?
    private var twoStartA = CGPoint.zero
    private var twoStartB = CGPoint.zero
    private var twoStartCentroid = CGPoint.zero
    private var twoStartSpan: CGFloat = 0
    private var twoLastCentroid = CGPoint.zero
    private var twoStartTime: TimeInterval = 0
    private var maxTwoPan: CGFloat = 0
    private var maxTwoSpanDelta: CGFloat = 0
    private var allowRightTap = false
    private var zoomLockSpan: CGFloat = 1

    private var threeLastCentroid = CGPoint.zero

    var needsLongPressTimer: Bool { phase == .singleUndecided }

    mutating func reset() {
        phase = .idle; sessionStart = 0; maxTouches = 0
        singleTouchID = nil; singleStart = .zero; singleLast = .zero; singleTravel = 0
        twoIDA = nil; twoIDB = nil; twoStartA = .zero; twoStartB = .zero
        twoStartCentroid = .zero; twoStartSpan = 0; twoLastCentroid = .zero
        twoStartTime = 0; maxTwoPan = 0; maxTwoSpanDelta = 0
        allowRightTap = false; zoomLockSpan = 1; threeLastCentroid = .zero
    }

    mutating func touchesBegan(active: [TouchPointSample], at now: TimeInterval) -> [TouchArbiterAction] {
        guard !active.isEmpty else { return [] }
        if phase == .idle {
            sessionStart = now
            maxTouches = active.count
            if active.count == 1 { beginSingleUndecided(active[0]) }
            else if active.count == 2 { beginTwoUndecided(active[0], active[1], at: now, allowRightTap: true) }
            else { beginThreePan(active) }
            return []
        }

        maxTouches = max(maxTouches, active.count)
        switch phase {
        case .singleUndecided:
            if active.count == 2 { beginTwoUndecided(active[0], active[1], at: now, allowRightTap: true) }
            else if active.count >= 3 { beginThreePan(active) }
            return []
        case .singlePan(let committed):
            let inGrace = !committed
                && (now - sessionStart <= Self.singleGraceDuration)
                && (singleTravel <= Self.singleGraceTravel)
            let closeAction: TouchArbiterAction = inGrace ? .cursorPanReverted : .cursorPanEnded
            if active.count == 2 {
                beginTwoUndecided(active[0], active[1], at: now, allowRightTap: inGrace)
                return [closeAction]
            } else if active.count >= 3 {
                beginThreePan(active)
                return [closeAction]
            }
            return []
        case .singleDrag, .absorbingLift, .idle:
            return []
        case .twoUndecided:
            if active.count >= 3 { beginThreePan(active) }
            return []
        case .twoScroll:
            if active.count >= 3 { beginThreePan(active); return [.scrollEnded] }
            return []
        case .twoZoom:
            if active.count >= 3 { beginThreePan(active); return [.zoomEnded] }
            return []
        case .threePan:
            threeLastCentroid = Self.centroid(of: active)
            return []
        }
    }

    mutating func touchesMoved(
        active: [TouchPointSample],
        at now: TimeInterval,
        zoomScale: CGFloat,
        minZoom: CGFloat = 1,
        maxZoom: CGFloat = 4
    ) -> [TouchArbiterAction] {
        guard !active.isEmpty else { return [] }
        switch phase {
        case .idle, .absorbingLift:
            return []
        case .singleUndecided:
            guard let sample = matchSingleTouch(in: active) else { return [] }
            let delta = CGPoint(x: sample.location.x - singleLast.x, y: sample.location.y - singleLast.y)
            singleLast = sample.location
            singleTravel += hypot(delta.x, delta.y)
            let disp = hypot(sample.location.x - singleStart.x, sample.location.y - singleStart.y)
            if disp >= Self.singlePanStartDistance || singleTravel >= Self.singlePanStartTravel {
                phase = .singlePan(committed: false)
                let initialDelta = CGPoint(x: sample.location.x - singleStart.x, y: sample.location.y - singleStart.y)
                return [.cursorPanBegan, .cursorPanChanged(delta: initialDelta, location: sample.location)]
            }
            return []
        case .singlePan(let committed):
            guard let sample = matchSingleTouch(in: active) else { return [] }
            let delta = CGPoint(x: sample.location.x - singleLast.x, y: sample.location.y - singleLast.y)
            singleLast = sample.location
            singleTravel += hypot(delta.x, delta.y)
            let nowCommitted = committed
                || (now - sessionStart > Self.singleGraceDuration)
                || (singleTravel > Self.singleGraceTravel)
            phase = .singlePan(committed: nowCommitted)
            return delta == .zero ? [] : [.cursorPanChanged(delta: delta, location: sample.location)]
        case .singleDrag:
            guard let sample = matchSingleTouch(in: active) else { return [] }
            let delta = CGPoint(x: sample.location.x - singleLast.x, y: sample.location.y - singleLast.y)
            singleLast = sample.location
            return [.dragChanged(delta: delta, location: sample.location)]
        case .twoUndecided:
            guard active.count == 2, let (a, b) = matchTwoTouches(in: active) else { return [] }
            return evaluateTwoFingerUndecided(a: a, b: b, zoomScale: zoomScale, minZoom: minZoom, maxZoom: maxZoom)
        case .twoScroll:
            guard active.count == 2 else { return [] }
            let c = Self.centroid(of: active)
            let delta = CGPoint(x: c.x - twoLastCentroid.x, y: c.y - twoLastCentroid.y)
            twoLastCentroid = c
            return delta == .zero ? [] : [.scrollChanged(delta: delta)]
        case .twoZoom:
            guard active.count == 2, let (a, b) = matchTwoTouches(in: active) else { return [] }
            let c = Self.midpoint(a, b)
            let span = Self.distance(a, b)
            twoLastCentroid = c
            return [.zoomChanged(scale: max(0.05, span / max(zoomLockSpan, 1)), centroid: c)]
        case .threePan:
            guard active.count >= 3 else { return [] }
            let c = Self.centroid(of: active)
            let delta = CGPoint(x: c.x - threeLastCentroid.x, y: c.y - threeLastCentroid.y)
            threeLastCentroid = c
            return delta == .zero ? [] : [.viewportPanChanged(delta: delta)]
        }
    }

    mutating func longPressFired() -> [TouchArbiterAction] {
        guard phase == .singleUndecided else { return [] }
        phase = .singleDrag
        return [.dragBegan(location: singleLast)]
    }

    mutating func touchesEnded(remaining: [TouchPointSample], at now: TimeInterval) -> [TouchArbiterAction] {
        switch phase {
        case .idle:
            return []
        case .singleUndecided:
            guard remaining.isEmpty else { return [] }
            let location = singleStart
            let isTap = maxTouches == 1 && (now - sessionStart) < Self.tapMaxDuration
            reset()
            return isTap ? [.tap(location: location)] : []
        case .singlePan:
            guard remaining.isEmpty || matchSingleTouch(in: remaining) == nil else { return [] }
            if remaining.isEmpty { reset() } else { phase = .absorbingLift }
            return [.cursorPanEnded]
        case .singleDrag:
            guard remaining.isEmpty || matchSingleTouch(in: remaining) == nil else { return [] }
            let endLocation = singleLast
            if remaining.isEmpty { reset() } else { phase = .absorbingLift }
            return [.dragEnded(location: endLocation)]
        case .twoUndecided:
            let canStillRightTap = allowRightTap
                && maxTouches == 2
                && (now - twoStartTime) < Self.tapMaxDuration
                && maxTwoPan < Self.twoTapMaxPan
                && maxTwoSpanDelta < Self.twoTapMaxSpanDelta
            if remaining.isEmpty {
                let anchor = twoStartCentroid
                reset()
                return canStillRightTap ? [.rightTap(location: anchor)] : []
            }
            if !canStillRightTap { phase = .absorbingLift }
            return []
        case .twoScroll:
            guard remaining.count < 2 else { return [] }
            if remaining.isEmpty { reset() } else { phase = .absorbingLift }
            return [.scrollEnded]
        case .twoZoom:
            guard remaining.count < 2 else { return [] }
            if remaining.isEmpty { reset() } else { phase = .absorbingLift }
            return [.zoomEnded]
        case .threePan:
            if remaining.count < 3 {
                if remaining.isEmpty { reset() } else { phase = .absorbingLift }
                return [.viewportPanEnded]
            }
            threeLastCentroid = Self.centroid(of: remaining)
            return []
        case .absorbingLift:
            if remaining.isEmpty { reset() }
            return []
        }
    }

    mutating func cancel() -> [TouchArbiterAction] {
        let actions: [TouchArbiterAction]
        switch phase {
        case .singlePan: actions = [.cursorPanEnded]
        case .singleDrag: actions = [.dragEnded(location: singleLast)]
        case .twoScroll: actions = [.scrollEnded]
        case .twoZoom: actions = [.zoomEnded]
        case .threePan: actions = [.viewportPanEnded]
        case .idle, .singleUndecided, .twoUndecided, .absorbingLift: actions = []
        }
        reset()
        return actions
    }

    private mutating func beginSingleUndecided(_ sample: TouchPointSample) {
        phase = .singleUndecided
        singleTouchID = sample.id
        singleStart = sample.location
        singleLast = sample.location
        singleTravel = 0
    }

    private mutating func beginTwoUndecided(
        _ first: TouchPointSample,
        _ second: TouchPointSample,
        at now: TimeInterval,
        allowRightTap: Bool
    ) {
        phase = .twoUndecided
        twoIDA = first.id; twoIDB = second.id
        twoStartA = first.location; twoStartB = second.location
        twoStartCentroid = Self.midpoint(first.location, second.location)
        twoStartSpan = Self.distance(first.location, second.location)
        twoLastCentroid = twoStartCentroid
        twoStartTime = now
        maxTwoPan = 0; maxTwoSpanDelta = 0
        self.allowRightTap = allowRightTap
    }

    private mutating func beginThreePan(_ active: [TouchPointSample]) {
        phase = .threePan
        threeLastCentroid = Self.centroid(of: active)
    }

    private mutating func evaluateTwoFingerUndecided(
        a: CGPoint,
        b: CGPoint,
        zoomScale: CGFloat,
        minZoom: CGFloat,
        maxZoom: CGFloat
    ) -> [TouchArbiterAction] {
        let c = Self.midpoint(a, b)
        let span = Self.distance(a, b)
        let panVec = CGPoint(x: c.x - twoStartCentroid.x, y: c.y - twoStartCentroid.y)
        let panDist = hypot(panVec.x, panVec.y)
        let spanDelta = span - twoStartSpan
        let absSpanDelta = abs(spanDelta)
        let scaleDelta = absSpanDelta / max(twoStartSpan, Self.zoomMinBaselineSpan)

        maxTwoPan = max(maxTwoPan, panDist)
        maxTwoSpanDelta = max(maxTwoSpanDelta, absSpanDelta)

        let va = CGPoint(x: a.x - twoStartA.x, y: a.y - twoStartA.y)
        let vb = CGPoint(x: b.x - twoStartB.x, y: b.y - twoStartB.y)
        let la = hypot(va.x, va.y), lb = hypot(vb.x, vb.y)
        let dotNorm: CGFloat = (la >= 4 && lb >= 4) ? (va.x * vb.x + va.y * vb.y) / (la * lb) : 0
        let fingersParallel = la >= 6 && lb >= 6 && dotNorm > 0.55
        let fingersOpposing = la >= 5 && lb >= 5 && dotNorm < 0.15

        let canZoomInDir = (spanDelta > 0 && zoomScale < maxZoom - 0.01)
            || (spanDelta < 0 && zoomScale > minZoom + 0.01)

        let shouldZoom = canZoomInDir && (
            (fingersOpposing && absSpanDelta >= 12 && scaleDelta >= 0.10)
            || (!fingersParallel && absSpanDelta >= 16 && scaleDelta >= 0.14 && absSpanDelta >= panDist * 1.05)
            || (absSpanDelta >= 28 && scaleDelta >= 0.22 && absSpanDelta >= panDist * 1.25)
        )
        if shouldZoom {
            phase = .twoZoom
            let deadzone = min(10, absSpanDelta * 0.7)
            let baseline = spanDelta > 0 ? min(span, twoStartSpan + deadzone) : max(span, twoStartSpan - deadzone)
            zoomLockSpan = max(baseline, 24)
            twoLastCentroid = c
            return [.zoomBegan(anchor: c), .zoomChanged(scale: max(0.05, span / zoomLockSpan), centroid: c)]
        }

        let shouldScroll = panDist >= 10 && (
            (fingersParallel && (!canZoomInDir || panDist >= absSpanDelta * 0.9 || scaleDelta < 0.18))
            || !canZoomInDir
            || (panDist >= 14 && panDist >= absSpanDelta * 1.35 && scaleDelta < 0.16)
        )
        if shouldScroll {
            phase = .twoScroll
            let step = CGPoint(x: c.x - twoLastCentroid.x, y: c.y - twoLastCentroid.y)
            twoLastCentroid = c
            return [.scrollBegan(anchor: twoStartCentroid, delta: step == .zero ? panVec : step)]
        }

        twoLastCentroid = c
        return []
    }

    private func matchSingleTouch(in active: [TouchPointSample]) -> TouchPointSample? {
        if let id = singleTouchID, let match = active.first(where: { $0.id == id }) { return match }
        return active.first
    }

    private func matchTwoTouches(in active: [TouchPointSample]) -> (CGPoint, CGPoint)? {
        guard active.count == 2 else { return nil }
        if let idA = twoIDA, let idB = twoIDB,
           let a = active.first(where: { $0.id == idA }),
           let b = active.first(where: { $0.id == idB }) {
            return (a.location, b.location)
        }
        return (active[0].location, active[1].location)
    }

    private static func midpoint(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
    }
    private static func distance(_ a: CGPoint, _ b: CGPoint) -> CGFloat {
        hypot(b.x - a.x, b.y - a.y)
    }
    private static func centroid(of samples: [TouchPointSample]) -> CGPoint {
        guard !samples.isEmpty else { return .zero }
        var x: CGFloat = 0, y: CGFloat = 0
        for s in samples { x += s.location.x; y += s.location.y }
        return CGPoint(x: x / CGFloat(samples.count), y: y / CGFloat(samples.count))
    }
}

/// Single UIKit direct-touch gesture recognizer backed by `RemoteTouchArbiter`.
@MainActor
final class RemoteTouchGestureRecognizer: UIGestureRecognizer {
    var zoomMetricsProvider: (() -> (current: CGFloat, min: CGFloat, max: CGFloat))?
    var onActions: (([TouchArbiterAction]) -> Void)?

    private var arbiter = RemoteTouchArbiter()
    private var trackedTouches: [ObjectIdentifier: UITouch] = [:]
    private var longPressWorkItem: DispatchWorkItem?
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
        let actions = arbiter.cancel()
        trackedTouches.removeAll()
        if !actions.isEmpty { onActions?(actions) }
        if state == .began || state == .changed { state = .cancelled }
        else if state == .possible { state = .failed }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesBegan(touches, with: event)
        trackedTouches = trackedTouches.filter { $0.value.phase != .ended && $0.value.phase != .cancelled }
        for touch in touches where touch.type == .direct {
            trackedTouches[ObjectIdentifier(touch)] = touch
        }
        let actions = arbiter.touchesBegan(active: currentSamples(), at: CACurrentMediaTime())
        syncLongPressTimer()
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
        syncLongPressTimer()
        emit(actions)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesEnded(touches, with: event)
        for touch in touches { trackedTouches.removeValue(forKey: ObjectIdentifier(touch)) }
        let actions = arbiter.touchesEnded(remaining: currentSamples(), at: CACurrentMediaTime())
        syncLongPressTimer()
        emit(actions)
        if trackedTouches.isEmpty {
            if state == .began || state == .changed || !actions.isEmpty { state = .ended }
            else if state == .possible { state = .failed }
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesCancelled(touches, with: event)
        cancelLongPressTimer()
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
    }

    private func currentSamples() -> [TouchPointSample] {
        let hostView = coordinateSpaceView ?? view
        return trackedTouches.values
            .filter { $0.phase != .ended && $0.phase != .cancelled }
            .map { TouchPointSample(id: ObjectIdentifier($0), location: $0.location(in: hostView)) }
    }

    private func syncLongPressTimer() {
        if arbiter.needsLongPressTimer {
            guard longPressWorkItem == nil else { return }
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                self.longPressWorkItem = nil
                self.emit(self.arbiter.longPressFired())
            }
            longPressWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + RemoteTouchArbiter.longPressDuration, execute: item)
        } else {
            cancelLongPressTimer()
        }
    }

    private func cancelLongPressTimer() {
        longPressWorkItem?.cancel()
        longPressWorkItem = nil
    }

    private func emit(_ actions: [TouchArbiterAction]) {
        if arbiter.phase != .idle && arbiter.phase != .singleUndecided && arbiter.phase != .twoUndecided {
            if state == .possible { state = .began }
            else if state == .began || state == .changed { state = .changed }
        }
        if !actions.isEmpty { onActions?(actions) }
    }
}
