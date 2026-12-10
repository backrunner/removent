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
        case idle, singleUndecided, tapDragPending, singlePan(committed: Bool), singleDrag
        case twoUndecided, twoScroll, twoZoom, threePan, absorbingLift
    }

    static let longPressDuration: TimeInterval = 0.24
    static let tapDragHoldDuration: TimeInterval = 0.18
    static let tapMaxDuration: TimeInterval = 0.26
    static let tapDragMaxGap: TimeInterval = 0.18
    static let tapDragMaxDistance: CGFloat = 28
    static let tapDragStartDistance: CGFloat = 4
    static let rapidTapCommitWindow: TimeInterval = 0.40
    static let singlePanStartDistance: CGFloat = 8
    static let singleGraceDuration: TimeInterval = 0.14
    static let singleGraceTravel: CGFloat = 26
    static let twoTapMaxPan: CGFloat = 12
    static let twoTapMaxSpanDelta: CGFloat = 14
    static let zoomMinBaselineSpan: CGFloat = 32

    var allowsTapDrag = false
    var allowsDragHandoff = false

    private(set) var phase: Phase = .idle
    private var sessionStart: TimeInterval = 0
    private var maxTouches = 0

    private var singleTouchID: ObjectIdentifier?
    private var singleStart = CGPoint.zero
    private var singleLast = CGPoint.zero
    private var singleTravel: CGFloat = 0
    private var dragTouchLocations: [ObjectIdentifier: CGPoint] = [:]

    private struct PendingTap: Equatable {
        let location: CGPoint
        let liftedAt: TimeInterval
    }

    // Persists across per-touch resets so a quick second touch can turn a tap into a clean
    // single-click drag (without emitting a phantom pre-click or double-click clickState).
    private var pendingTap: PendingTap?
    private var lastCommittedTapTime: TimeInterval?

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

    var longPressDelay: TimeInterval? {
        switch phase {
        case .singleUndecided: Self.longPressDuration
        case .tapDragPending: Self.tapDragHoldDuration
        default: nil
        }
    }

    var pendingTapDelay: TimeInterval? {
        phase == .idle && pendingTap != nil ? Self.tapDragMaxGap : nil
    }

    mutating func reset() {
        phase = .idle; sessionStart = 0; maxTouches = 0
        singleTouchID = nil; singleStart = .zero; singleLast = .zero; singleTravel = 0
        dragTouchLocations.removeAll()
        twoIDA = nil; twoIDB = nil; twoStartA = .zero; twoStartB = .zero
        twoStartCentroid = .zero; twoStartSpan = 0; twoLastCentroid = .zero
        twoStartTime = 0; maxTwoPan = 0; maxTwoSpanDelta = 0
        allowRightTap = false; zoomLockSpan = 1; threeLastCentroid = .zero
    }

    mutating func clearTapHistory() {
        pendingTap = nil
        lastCommittedTapTime = nil
    }

    mutating func pendingTapFired(at now: TimeInterval) -> [TouchArbiterAction] {
        guard phase == .idle, let pending = pendingTap else { return [] }
        pendingTap = nil
        lastCommittedTapTime = now
        return [.tap(location: pending.location)]
    }

    private mutating func flushPendingTap(at now: TimeInterval) -> [TouchArbiterAction] {
        guard let pending = pendingTap else { return [] }
        pendingTap = nil
        lastCommittedTapTime = now
        return [.tap(location: pending.location)]
    }

    mutating func touchesBegan(active: [TouchPointSample], at now: TimeInterval) -> [TouchArbiterAction] {
        guard !active.isEmpty else { return [] }
        if phase == .idle {
            sessionStart = now
            maxTouches = active.count
            if active.count == 1 {
                if allowsTapDrag,
                   let pending = pendingTap,
                   now >= pending.liftedAt,
                   (now - pending.liftedAt) <= Self.tapDragMaxGap,
                   Self.distance(active[0].location, pending.location) <= Self.tapDragMaxDistance {
                    beginTapDragPending(active[0])
                    return []
                }
                let flushed = flushPendingTap(at: now)
                beginSingleUndecided(active[0])
                return flushed
            } else if active.count == 2 {
                let flushed = flushPendingTap(at: now)
                beginTwoUndecided(active[0], active[1], at: now, allowRightTap: true)
                return flushed
            } else {
                let flushed = flushPendingTap(at: now)
                beginThreePan(active)
                return flushed
            }
        }

        maxTouches = max(maxTouches, active.count)
        switch phase {
        case .singleUndecided, .tapDragPending:
            let flushed = flushPendingTap(at: now)
            if active.count == 2 { beginTwoUndecided(active[0], active[1], at: now, allowRightTap: true) }
            else if active.count >= 3 { beginThreePan(active) }
            return flushed
        case .singlePan(let committed):
            clearTapHistory()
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
        case .singleDrag:
            if allowsDragHandoff {
                for sample in active where dragTouchLocations[sample.id] == nil {
                    dragTouchLocations[sample.id] = sample.location
                }
            }
            return []
        case .absorbingLift, .idle:
            return []
        case .twoUndecided:
            if active.count >= 3 { beginThreePan(active) }
            else if active.contains(where: { $0.id != twoIDA && $0.id != twoIDB }) {
                // One finger lifted and was replaced before the other lifted.
                phase = .absorbingLift
            }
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
            // Use net displacement rather than cumulative 120Hz micro-jitter so holding
            // a finger still reliably engages long-press drag without aborting into pan.
            let disp = hypot(sample.location.x - singleStart.x, sample.location.y - singleStart.y)
            if disp >= Self.singlePanStartDistance {
                phase = .singlePan(committed: false)
                clearTapHistory()
                let initialDelta = CGPoint(x: sample.location.x - singleStart.x, y: sample.location.y - singleStart.y)
                return [.cursorPanBegan, .cursorPanChanged(delta: initialDelta, location: sample.location)]
            }
            return []
        case .tapDragPending:
            guard let sample = matchSingleTouch(in: active) else { return [] }
            let delta = CGPoint(x: sample.location.x - singleLast.x, y: sample.location.y - singleLast.y)
            singleLast = sample.location
            singleTravel += hypot(delta.x, delta.y)
            let disp = hypot(sample.location.x - singleStart.x, sample.location.y - singleStart.y)
            if disp >= Self.tapDragStartDistance {
                phase = .singleDrag
                clearTapHistory()
                dragTouchLocations = [sample.id: sample.location]
                let initialDelta = CGPoint(x: sample.location.x - singleStart.x, y: sample.location.y - singleStart.y)
                return [.dragBegan(location: singleStart), .dragChanged(delta: initialDelta, location: sample.location)]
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
            if allowsDragHandoff && active.count > 1 {
                var bestDelta = CGPoint.zero
                var bestDistSq: CGFloat = 0
                var updated: [ObjectIdentifier: CGPoint] = [:]
                for sample in active {
                    if let prev = dragTouchLocations[sample.id] {
                        let dx = sample.location.x - prev.x
                        let dy = sample.location.y - prev.y
                        let distSq = dx * dx + dy * dy
                        if distSq > bestDistSq {
                            bestDistSq = distSq
                            bestDelta = CGPoint(x: dx, y: dy)
                        }
                    }
                    updated[sample.id] = sample.location
                }
                dragTouchLocations = updated
                if let primary = matchSingleTouch(in: active) {
                    singleLast = primary.location
                }
                return bestDelta == .zero ? [] : [.dragChanged(delta: bestDelta, location: singleLast)]
            }
            guard let sample = matchSingleTouch(in: active) else { return [] }
            let delta = CGPoint(x: sample.location.x - singleLast.x, y: sample.location.y - singleLast.y)
            singleLast = sample.location
            dragTouchLocations = [sample.id: sample.location]
            return delta == .zero ? [] : [.dragChanged(delta: delta, location: sample.location)]
        case .twoUndecided:
            if active.count == 1, let sample = active.first {
                let start = sample.id == twoIDA ? twoStartA : twoStartB
                if Self.distance(sample.location, start) >= Self.twoTapMaxPan {
                    phase = .absorbingLift
                }
                return []
            }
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
        guard phase == .singleUndecided || phase == .tapDragPending else { return [] }
        phase = .singleDrag
        clearTapHistory()
        if let id = singleTouchID {
            dragTouchLocations = [id: singleLast]
        }
        return [.dragBegan(location: singleStart)]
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
            guard isTap else {
                clearTapHistory()
                return []
            }
            let followsRecentTap = lastCommittedTapTime.map { now >= $0 && (now - $0) <= Self.rapidTapCommitWindow } ?? false
            if allowsTapDrag && !followsRecentTap {
                pendingTap = PendingTap(location: location, liftedAt: now)
                return []
            }
            pendingTap = nil
            lastCommittedTapTime = now
            return [.tap(location: location)]
        case .tapDragPending:
            guard remaining.isEmpty else { return [] }
            let location = singleStart
            let isTap = maxTouches == 1 && (now - sessionStart) < Self.tapMaxDuration
            let firstTap = pendingTap
            pendingTap = nil
            reset()
            var actions: [TouchArbiterAction] = []
            if let firstTap {
                actions.append(.tap(location: firstTap.location))
            }
            if isTap {
                actions.append(.tap(location: location))
                lastCommittedTapTime = now
            } else if firstTap != nil {
                lastCommittedTapTime = now
            }
            return actions
        case .singlePan:
            guard remaining.isEmpty || matchSingleTouch(in: remaining) == nil else { return [] }
            if remaining.isEmpty { reset() } else { phase = .absorbingLift }
            return [.cursorPanEnded]
        case .singleDrag:
            if allowsDragHandoff {
                var updated: [ObjectIdentifier: CGPoint] = [:]
                for sample in remaining {
                    updated[sample.id] = sample.location
                }
                dragTouchLocations = updated
                if let next = remaining.first {
                    if matchSingleTouch(in: remaining) == nil {
                        singleTouchID = next.id
                        singleLast = next.location
                    }
                    return []
                }
            }
            guard remaining.isEmpty || matchSingleTouch(in: remaining) == nil else { return [] }
            let endLocation = singleLast
            clearTapHistory()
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
        case .idle, .singleUndecided, .tapDragPending, .twoUndecided, .absorbingLift: actions = []
        }
        clearTapHistory()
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

    private mutating func beginTapDragPending(_ sample: TouchPointSample) {
        phase = .tapDragPending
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

        // A pinch at either zoom limit is still a local gesture. The canvas
        // clamps its scale and can follow a reversal within the same gesture.
        let shouldZoom = (fingersOpposing && absSpanDelta >= 12 && scaleDelta >= 0.10)
            || (!fingersParallel && absSpanDelta >= 16 && scaleDelta >= 0.14 && absSpanDelta >= panDist * 1.05)
            || (absSpanDelta >= 28 && scaleDelta >= 0.22 && absSpanDelta >= panDist * 1.25)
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
            || (panDist >= 14 && panDist >= absSpanDelta * 1.35 && scaleDelta < 0.16)
        )
        if shouldScroll {
            phase = .twoScroll
            twoLastCentroid = c
            return [.scrollBegan(anchor: twoStartCentroid, delta: panVec)]
        }

        twoLastCentroid = c
        return []
    }

    private func matchSingleTouch(in active: [TouchPointSample]) -> TouchPointSample? {
        guard let id = singleTouchID else { return active.first }
        return active.first(where: { $0.id == id })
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
