import UIKit
import CoreVideo

/// Coordinates are always measured in the image view's unzoomed coordinate space.
/// Pinch zoom and three-finger pan are local; two-finger pan scrolls the remote.
@MainActor
final class CanvasView: UIView, UIScrollViewDelegate, UIGestureRecognizerDelegate {
    weak var model: ControllerModel? {
        didSet { nativeOverlay.model = model }
    }
    var modifiers = 0
    var onWindowSizeChange: ((CGSize) -> Void)?
    var onKeyboardFrameChange: ((CGRect) -> Void)?
    private var reportedWindowSize = CGSize.zero
    private var reportedKeyboardFrame = CGRect.zero
    var touchMode: TouchMode = .direct {
        didSet {
            guard oldValue != touchMode else { return }
            touchGesture.cancelActiveGesture()
            releaseDrag()
            if touchMode == .nativeTouch { fitToScreen() }
            updateCursor()
            syncTouchOverlay()
        }
    }
    var fitRequest = 0 {
        didSet { if oldValue != fitRequest { fitToScreen() } }
    }
    var typingViewport: CGRect? {
        didSet { if oldValue != typingViewport { setNeedsLayout() } }
    }
    var hostOS: RemoteHostOS = .macOS {
        didSet {
            guard oldValue != hostOS else { return }
            if !usingDynamicCursor {
                applyDefaultCursor()
            }
        }
    }
    private var lastCanvasSize = CGSize.zero
    private var lastClick: CGPoint?
    private var centerBeforeTyping: CGPoint?
    private var fitsTypingArea = false
    private let cursor = UIImageView()
    private let dragRing = UIView()
    private let dragFeedback = UIImpactFeedbackGenerator(style: .light)
    private(set) var cursorAppearance = RemoteCursorRenderer.defaultCursor(for: .macOS)
    private var usingDynamicCursor = false
    private var remoteCursorHidden = false
    // Store a fraction of the desktop so an adaptive stream resize keeps the target.
    private var cursorPosition = CGPoint(x: 0.5, y: 0.5)
    private var savedCursorBeforePan: CGPoint?
    private var savedOffsetBeforePan: CGPoint?
    private lazy var touchGesture = RemoteTouchGestureRecognizer(coordinateSpaceView: self)
    private var pinchAnchor = CGPoint.zero
    private var initialZoom: CGFloat = 1
    private let mousePress = UILongPressGestureRecognizer()
    private let pointerHover = UIHoverGestureRecognizer()
    private var wheelActive = false
    let keyboard = RemoteKeyboard()
    private let scroll = UIScrollView()
    private let image = RemoteVideoView()
    private let nativeOverlay = NativeTouchOverlay()
    private var remoteSize = CGSize.zero
    private var dragging = false
    private var lastDragPoint: CGPoint?
    private var connected = false

    func setInputAllowed(_ allowed: Bool) {
        guard scroll.isUserInteractionEnabled != allowed else { return }
        if !allowed {
            touchGesture.cancelActiveGesture()
            releaseDrag()
            nativeOverlay.cancelActiveTouches()
        }
        scroll.isUserInteractionEnabled = allowed
        nativeOverlay.isUserInteractionEnabled = allowed
    }

    func setConnected(_ value: Bool) {
        guard value != connected else { return }
        connected = value
        if !value {
            touchGesture.cancelActiveGesture()
            dragging = false; lastDragPoint = nil; wheelActive = false
            savedCursorBeforePan = nil; savedOffsetBeforePan = nil
            lastClick = nil; centerBeforeTyping = nil; fitsTypingArea = false
            cursorPosition = CGPoint(x: 0.5, y: 0.5); cursor.isHidden = true
            setDragRingVisible(false, animated: false)
            usingDynamicCursor = false; remoteCursorHidden = false
            applyDefaultCursor()
            image.image = nil; remoteSize = .zero
            scroll.zoomScale = 1
        }
        syncTouchOverlay()
    }
    private func syncTouchOverlay() {
        let active = connected && touchMode == .nativeTouch
        if active {
            touchGesture.cancelActiveGesture()
        } else {
            nativeOverlay.cancelActiveTouches()
        }
        nativeOverlay.isHidden = !active
        scroll.panGestureRecognizer.isEnabled = false
        touchGesture.isEnabled = !active
    }

    override init(frame: CGRect) {
        super.init(frame:frame)
        backgroundColor = .black
        scroll.accessibilityIdentifier = "remoteViewport"
        scroll.delegate = self; scroll.minimumZoomScale = 1; scroll.maximumZoomScale = 4
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.bounces = false; scroll.bouncesZoom = false
        scroll.panGestureRecognizer.isEnabled = false
        scroll.pinchGestureRecognizer?.isEnabled = false
        scroll.showsHorizontalScrollIndicator = false; scroll.showsVerticalScrollIndicator = false
        addSubview(scroll); scroll.addSubview(image)
        nativeOverlay.imageView = image
        nativeOverlay.model = model
        addSubview(nativeOverlay)
        dragRing.bounds = CGRect(x: 0, y: 0, width: 22, height: 22)
        dragRing.layer.cornerRadius = 11
        dragRing.backgroundColor = UIColor.systemBlue.withAlphaComponent(0.18)
        dragRing.layer.borderColor = UIColor.systemBlue.withAlphaComponent(0.78).cgColor
        dragRing.layer.borderWidth = 1.5
        dragRing.layer.shadowColor = UIColor.black.cgColor
        dragRing.layer.shadowOpacity = 0.25
        dragRing.layer.shadowOffset = .zero
        dragRing.layer.shadowRadius = 2
        dragRing.isUserInteractionEnabled = false
        dragRing.isAccessibilityElement = false
        dragRing.isHidden = true
        dragRing.alpha = 0
        addSubview(dragRing)
        cursor.contentMode = .scaleToFill
        cursor.layer.minificationFilter = .linear
        cursor.layer.magnificationFilter = .linear
        cursor.isUserInteractionEnabled = false
        cursor.isAccessibilityElement = false
        applyDefaultCursor()
        addSubview(cursor)
        image.isUserInteractionEnabled = true
        image.isAccessibilityElement = true
        image.accessibilityTraits = .image
        image.accessibilityIdentifier = "remotePicture"
        image.accessibilityLabel = L("Computer screen", "电脑屏幕")
        image.layer.minificationFilter = .linear; image.layer.magnificationFilter = .linear
        keyboard.isAccessibilityElement = false; addSubview(keyboard)
        keyboard.sendText = { [weak self] text in
            guard let self else { return }
            if self.modifiers != 0, text.count == 1, let scalar = text.unicodeScalars.first,
                let key = RemoteKeyboard.macKeyStroke(for: scalar) {
                self.model?.key(key.code, modifiers: self.modifiers | key.modifiers)
            }
            else { self.model?.text(text) }
        }
        keyboard.sendKey = { [weak self] code, mods, down in
            guard let self else { return }
            self.model?.input(["kind":"key", "code":code,
                "modifiers":mods | (down ? self.modifiers : 0), "down":down])
        }
        keyboard.backspace = { [weak self] in
            self?.model?.key(51, modifiers:self?.modifiers ?? 0)
        }
        // Unified direct-touch arbiter eliminates conflicts between cursor movement,
        // two-finger remote scrolling, pinch zoom, right-click tap, and three-finger pan.
        touchGesture.zoomMetricsProvider = { [weak self] in
            guard let self else { return (1, 1, 4) }
            return (self.scroll.zoomScale, self.scroll.minimumZoomScale, self.scroll.maximumZoomScale)
        }
        touchGesture.interactionConfigProvider = { [weak self] in
            guard let self else { return (false, false) }
            let isTrackpad = self.touchMode == .trackpad
            return (
                allowsTapDrag: isTrackpad,
                allowsDragHandoff: isTrackpad
            )
        }
        touchGesture.onPrepareDragHaptic = { [weak self] in
            self?.dragFeedback.prepare()
        }
        touchGesture.onActions = { [weak self] actions in
            self?.handleTouchActions(actions)
        }
        scroll.addGestureRecognizer(touchGesture)

        let pointer = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
        pointerHover.addTarget(self, action: #selector(hover(_:)))
        image.addGestureRecognizer(pointerHover)
        mousePress.addTarget(self, action: #selector(mouseDrag(_:)))
        mousePress.allowedTouchTypes = pointer
        mousePress.delegate = self
        mousePress.minimumPressDuration = 0
        image.addGestureRecognizer(mousePress)
        let secondaryClick = UITapGestureRecognizer(target: self, action: #selector(secondaryClick(_:)))
        secondaryClick.allowedTouchTypes = pointer
        secondaryClick.buttonMaskRequired = .secondary
        image.addGestureRecognizer(secondaryClick)
        let pointerScroll = UIPanGestureRecognizer(target: self, action: #selector(mouseScroll(_:)))
        pointerScroll.allowedTouchTypes = []
        pointerScroll.allowedScrollTypesMask = .all
        image.addGestureRecognizer(pointerScroll)
        // The guide is local to this scene and tracks docked and floating
        // keyboards through rotation, live resizing and display transitions.
        keyboardLayoutGuide.followsUndockedKeyboard = true
        keyboardLayoutGuide.usesBottomSafeArea = false
        keyboard.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            keyboard.leadingAnchor.constraint(equalTo: leadingAnchor),
            keyboard.bottomAnchor.constraint(equalTo: keyboardLayoutGuide.topAnchor),
            keyboard.widthAnchor.constraint(equalToConstant: 1),
            keyboard.heightAnchor.constraint(equalToConstant: 1)
        ])
    }
    required init?(coder:NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func didMoveToWindow() { super.didMoveToWindow(); reportWindowSize() }
    override func layoutSubviews() {
        super.layoutSubviews()
        reportWindowSize()
        layoutViewport()
        nativeOverlay.frame = scroll.isHidden ? .zero : scroll.frame
        let intersection = bounds.intersection(keyboardLayoutGuide.layoutFrame)
        let frame = intersection.isEmpty ? .zero : intersection
        if frame != reportedKeyboardFrame {
            reportedKeyboardFrame = frame
            DispatchQueue.main.async { [weak self] in self?.onKeyboardFrameChange?(frame) }
        }
    }
    private func layoutViewport() {
        guard !bounds.isEmpty else { return }
        let viewport = typingViewport.map { bounds.intersection($0) } ?? bounds
        guard !viewport.isEmpty else { scroll.isHidden = true; cursor.isHidden = true; dragRing.isHidden = true; return }
        scroll.isHidden = false
        let resized = lastCanvasSize != bounds.size
        guard resized || scroll.frame != viewport || (centerBeforeTyping != nil) != (typingViewport != nil) else { return }

        let center = pictureCenter()
        let previouslyFitTypingArea = fitsTypingArea
        let target: CGPoint
        if typingViewport != nil {
            if centerBeforeTyping == nil {
                centerBeforeTyping = center
                // An already-focused remote field (such as a Mac unlock prompt)
                // has no local click location. Keep the entire fitted desktop visible.
                fitsTypingArea = lastClick == nil && scroll.zoomScale == 1
            }
            target = lastClick ?? center
        } else {
            target = centerBeforeTyping ?? center
            centerBeforeTyping = nil
            fitsTypingArea = false
        }
        let refit = resized || fitsTypingArea || previouslyFitTypingArea
        let zoom = previouslyFitTypingArea && !fitsTypingArea ? 1 : scroll.zoomScale
        if refit { scroll.setZoomScale(1, animated: false) }
        scroll.frame = viewport
        lastCanvasSize = bounds.size
        if refit {
            fit()
            scroll.setZoomScale(zoom, animated: false)
        }
        centerImage()
        centerPicture(on: target)
        updateCursor()
    }
    private func pictureCenter() -> CGPoint {
        guard image.bounds.width > 0, image.bounds.height > 0 else { return CGPoint(x: 0.5, y: 0.5) }
        let point = convert(CGPoint(x: scroll.frame.midX, y: scroll.frame.midY), to: image)
        return Self.normalizedPictureCenter(point, imageSize: image.bounds.size, zoomScale: scroll.zoomScale)
    }
    private func centerPicture(on target: CGPoint) {
        let point = image.convert(CGPoint(x: target.x * image.bounds.width, y: target.y * image.bounds.height), to: self)
        panPicture(by: CGPoint(x: scroll.frame.midX - point.x, y: scroll.frame.midY - point.y))
    }
    private func reportWindowSize() {
        guard let size = window?.bounds.size, size != reportedWindowSize else { return }
        reportedWindowSize = size
        // UIKit layout can run during a SwiftUI update; publish after that pass.
        DispatchQueue.main.async { [weak self] in self?.onWindowSizeChange?(size) }
    }
    func show(_ frame: CGImage) {
        let size = CGSize(width:frame.width, height:frame.height)
        updateRemoteSize(size)
        image.image = UIImage(cgImage:frame)
    }
    func show(_ surface: CVPixelBuffer, pts: Int64, generation: UInt64) {
        let size = CGSize(width:CVPixelBufferGetWidth(surface), height:CVPixelBufferGetHeight(surface))
        updateRemoteSize(size)
        image.show(surface) { [weak model] at in model?.didPresent(pts:pts, at:at, generation:generation) }
    }
    private func updateRemoteSize(_ size: CGSize) {
        guard remoteSize != size else { return }
        let previous = remoteSize
        remoteSize = size
        // Adaptive encoders may change resolution without changing the desktop.
        if previous == .zero || abs(previous.width / previous.height - size.width / size.height) > 0.005 {
            scroll.zoomScale = 1
            fit()
        }
        updateCursor()
    }
    private func fit() {
        let fitted = Self.displaySize(remoteSize: remoteSize, viewport: fitsTypingArea ? scroll.bounds.size : bounds.size)
        guard fitted != .zero else { return }
        image.frame = CGRect(origin: .zero, size: fitted)
        scroll.contentSize = fitted
        centerImage()
        centerPicture(on: typingViewport == nil ? CGPoint(x: 0.5, y: 0.5) : lastClick ?? CGPoint(x: 0.5, y: 0.5))
        updateCursor()
    }
    private func fitToScreen() {
        lastClick = nil
        centerBeforeTyping = typingViewport == nil ? nil : CGPoint(x: 0.5, y: 0.5)
        scroll.setZoomScale(1, animated: false)
        fitsTypingArea = typingViewport != nil
        fit()
    }
    private func centerImage() {
        let x = max(0, (scroll.bounds.width - image.frame.width) / 2)
        let y = max(0, (scroll.bounds.height - image.frame.height) / 2)
        scroll.contentInset = UIEdgeInsets(top: y, left: x, bottom: y, right: x)
    }
    func viewForZooming(in scrollView: UIScrollView) -> UIView? { image }
    func scrollViewDidZoom(_ scrollView: UIScrollView) { centerImage(); updateCursor() }
    func scrollViewDidScroll(_ scrollView: UIScrollView) { updateCursor() }

    private func point(_ gesture: UIGestureRecognizer, clamp: Bool = false) -> CGPoint? {
        let location = gesture.location(in: image)
        guard clamp || image.bounds.contains(location) else { return nil }
        return Self.remotePoint(location, imageSize: image.bounds.size, remoteSize: remoteSize)
    }
    private func point(at locationInSelf: CGPoint, clamp: Bool = false) -> CGPoint? {
        let location = convert(locationInSelf, to: image)
        guard clamp || image.bounds.contains(location) else { return nil }
        return Self.remotePoint(location, imageSize: image.bounds.size, remoteSize: remoteSize)
    }
    private var cursorPoint: CGPoint? {
        Self.remotePoint(cursorPosition, imageSize: CGSize(width: 1, height: 1), remoteSize: remoteSize)
    }
    func applyCursor(_ update: RemoteCursorUpdate) {
        switch update {
        case .default:
            usingDynamicCursor = false
            remoteCursorHidden = false
            applyDefaultCursor()
        case .hidden:
            remoteCursorHidden = true
            updateCursor()
        case let .bitmap(width, height, hotspotX, hotspotY, rgba):
            if let rendered = RemoteCursorRenderer.bitmapCursor(
                width: width, height: height, hotspotX: hotspotX, hotspotY: hotspotY, rgba: rgba
            ) {
                usingDynamicCursor = true
                remoteCursorHidden = false
                cursorAppearance = rendered
                cursor.image = rendered.image
                updateCursor()
            } else {
                usingDynamicCursor = false
                remoteCursorHidden = false
                applyDefaultCursor()
            }
        }
    }
    private func applyDefaultCursor() {
        cursorAppearance = RemoteCursorRenderer.defaultCursor(for: hostOS)
        cursor.image = cursorAppearance.image
        updateCursor()
    }
    var renderedCursorFrame: CGRect { cursor.frame }
    private func updateCursor() {
        updateDragRingPosition()
        cursor.isHidden = !connected || touchMode != .trackpad || remoteSize == .zero || remoteCursorHidden
        guard !cursor.isHidden else { return }
        let tip = image.convert(CGPoint(x: cursorPosition.x * image.bounds.width,
                                        y: cursorPosition.y * image.bounds.height), to: self)
        cursor.isHidden = !scroll.frame.contains(tip) || scroll.isHidden
        let scale = Self.cursorDisplayScale(imageSize: image.frame.size)
        cursor.frame = CGRect(
            x: tip.x - cursorAppearance.hotspot.x * scale,
            y: tip.y - cursorAppearance.hotspot.y * scale,
            width: cursorAppearance.size.width * scale,
            height: cursorAppearance.size.height * scale
        )
    }
    private func updateDragRingPosition() {
        guard dragging, connected, remoteSize != .zero, !scroll.isHidden else { return }
        let normalized: CGPoint
        if touchMode == .trackpad {
            normalized = cursorPosition
        } else if let last = lastDragPoint {
            normalized = CGPoint(x: last.x / remoteSize.width, y: last.y / remoteSize.height)
        } else {
            return
        }
        let tip = image.convert(CGPoint(x: normalized.x * image.bounds.width,
                                        y: normalized.y * image.bounds.height), to: self)
        dragRing.center = tip
        if !scroll.frame.contains(tip) {
            dragRing.isHidden = true
        } else if dragRing.alpha > 0 {
            dragRing.isHidden = false
        }
    }
    private func setDragRingVisible(_ visible: Bool, animated: Bool) {
        if visible {
            let diameter: CGFloat = touchMode == .trackpad ? 22 : 52
            if dragRing.bounds.width != diameter {
                dragRing.bounds = CGRect(x: 0, y: 0, width: diameter, height: diameter)
                dragRing.layer.cornerRadius = diameter / 2
            }
            updateDragRingPosition()
            dragRing.isHidden = !connected || scroll.isHidden
            guard !dragRing.isHidden else { return }
            if animated {
                dragRing.transform = CGAffineTransform(scaleX: 1.2, y: 1.2)
                UIView.animate(withDuration: 0.12, delay: 0, options: [.curveEaseOut, .beginFromCurrentState]) {
                    self.dragRing.alpha = 1
                    self.dragRing.transform = .identity
                }
            } else {
                dragRing.alpha = 1
                dragRing.transform = .identity
            }
        } else {
            if animated && !dragRing.isHidden {
                UIView.animate(withDuration: 0.12, delay: 0, options: [.curveEaseOut, .beginFromCurrentState]) {
                    self.dragRing.alpha = 0
                } completion: { _ in
                    if !self.dragging {
                        self.dragRing.isHidden = true
                    }
                }
            } else {
                dragRing.alpha = 0
                dragRing.isHidden = true
            }
        }
    }
    private func moveCursor(by delta: CGPoint) {
        let size = image.frame.size
        guard size.width > 0, size.height > 0 else { return }
        cursorPosition.x = min(1, max(0, cursorPosition.x + delta.x / size.width))
        cursorPosition.y = min(1, max(0, cursorPosition.y + delta.y / size.height))
        if scroll.zoomScale > 1.01 || typingViewport != nil {
            let location = image.convert(CGPoint(x: cursorPosition.x * image.bounds.width,
                                                 y: cursorPosition.y * image.bounds.height), to: scroll)
            scroll.scrollRectToVisible(CGRect(x: location.x - 20, y: location.y - 20, width: 40, height: 40), animated: false)
        }
        updateCursor()
    }
    private func send(_ point:CGPoint, buttons:Int, action:String) {
        let normalized = CGPoint(x: point.x / remoteSize.width, y: point.y / remoteSize.height)
        if touchMode == .direct { cursorPosition = normalized }
        if action == "LeftDown" || action == "LeftUp" { lastClick = normalized }
        model?.input(["kind":"pointer", "width":Int(remoteSize.width), "height":Int(remoteSize.height),
            "x":point.x, "y":point.y, "buttons":buttons, "action":action])
    }
    private func click(at p: CGPoint?, secondary: Bool) {
        guard let p else { return }
        send(p, buttons: secondary ? 2 : 1, action: secondary ? "RightDown" : "LeftDown")
        send(p, buttons: 0, action: secondary ? "RightUp" : "LeftUp")
    }
    @objc private func secondaryClick(_ gesture: UITapGestureRecognizer) {
        click(at: point(gesture), secondary: true)
    }
    private func handleTouchActions(_ actions: [TouchArbiterAction]) {
        for action in actions {
            switch action {
            case let .tap(location):
                click(at: touchMode == .trackpad ? cursorPoint : point(at: location), secondary: false)
            case let .rightTap(location):
                click(at: touchMode == .trackpad ? cursorPoint : point(at: location), secondary: true)
            case .cursorPanBegan:
                savedCursorBeforePan = cursorPosition
                savedOffsetBeforePan = scroll.contentOffset
            case let .cursorPanChanged(delta, _):
                if touchMode == .trackpad {
                    moveCursor(by: delta)
                    if let p = cursorPoint { send(p, buttons: 0, action: "Moved") }
                } else if scroll.zoomScale > 1 || typingViewport != nil {
                    panPicture(by: delta)
                }
            case .cursorPanReverted:
                if let saved = savedOffsetBeforePan { scroll.contentOffset = saved }
                if touchMode == .trackpad, let saved = savedCursorBeforePan {
                    cursorPosition = saved
                    updateCursor()
                    if let p = cursorPoint { send(p, buttons: 0, action: "Moved") }
                }
                savedCursorBeforePan = nil
                savedOffsetBeforePan = nil
            case .cursorPanEnded:
                savedCursorBeforePan = nil
                savedOffsetBeforePan = nil
            case let .dragBegan(location):
                let p = touchMode == .trackpad ? cursorPoint : point(at: location, clamp: false)
                if p != nil { dragFeedback.impactOccurred() }
                handleDrag(.began, point: p)
            case let .dragChanged(delta, location):
                if touchMode == .trackpad && dragging {
                    moveCursor(by: delta)
                }
                let p = touchMode == .trackpad ? cursorPoint : point(at: location, clamp: dragging)
                handleDrag(.changed, point: p)
                if touchMode == .direct {
                    updateDragRingPosition()
                }
            case let .dragEnded(location):
                let p = touchMode == .trackpad ? cursorPoint : point(at: location, clamp: dragging)
                handleDrag(.ended, point: p)
            case let .scrollBegan(anchor, delta):
                if touchMode == .direct {
                    guard let p = point(at: anchor) else { continue }
                    send(p, buttons: 0, action: "Moved")
                }
                sendScroll(delta, phase: "Began")
                wheelActive = true
            case let .scrollChanged(delta):
                if wheelActive {
                    sendScroll(delta, phase: "Changed")
                }
            case .scrollEnded:
                if wheelActive {
                    sendScroll(.zero, phase: "Ended")
                }
                wheelActive = false
            case let .zoomBegan(anchor):
                guard remoteSize != .zero else { continue }
                initialZoom = scroll.zoomScale
                pinchAnchor = convert(anchor, to: image)
            case let .zoomChanged(scale, centroid):
                guard remoteSize != .zero else { continue }
                let targetScale = min(scroll.maximumZoomScale, max(scroll.minimumZoomScale, initialZoom * scale))
                scroll.setZoomScale(targetScale, animated: false)
                let anchor = image.convert(pinchAnchor, to: self)
                panPicture(by: CGPoint(x: centroid.x - anchor.x, y: centroid.y - anchor.y))
            case .zoomEnded:
                if scroll.zoomScale < 1.03 {
                    scroll.setZoomScale(1, animated: false)
                    centerImage()
                }
                keepTrackpadCursorInViewportIfNeeded()
            case let .viewportPanChanged(delta):
                if scroll.zoomScale > 1 || typingViewport != nil {
                    panPicture(by: delta)
                }
            case .viewportPanEnded:
                keepTrackpadCursorInViewportIfNeeded()
            }
        }
    }
    private func keepTrackpadCursorInViewportIfNeeded() {
        guard connected, touchMode == .trackpad, remoteSize != .zero,
              scroll.zoomScale > 1.01, !scroll.isHidden,
              image.bounds.width > 0, image.bounds.height > 0 else { return }
        let imageFrameInSelf = image.convert(image.bounds, to: self)
        let visible = scroll.frame.intersection(imageFrameInSelf)
        guard visible.width > 2, visible.height > 2 else { return }
        let tip = image.convert(CGPoint(x: cursorPosition.x * image.bounds.width,
                                        y: cursorPosition.y * image.bounds.height), to: self)
        let checkMarginX = min(16, visible.width / 4)
        let checkMarginY = min(16, visible.height / 4)
        guard !visible.insetBy(dx: checkMarginX, dy: checkMarginY).contains(tip) else { return }
        let targetInsetX = min(24, visible.width / 4)
        let targetInsetY = min(24, visible.height / 4)
        let targetRect = visible.insetBy(dx: targetInsetX, dy: targetInsetY)
        let clampedSelf = CGPoint(
            x: min(max(tip.x, targetRect.minX), targetRect.maxX),
            y: min(max(tip.y, targetRect.minY), targetRect.maxY)
        )
        let clampedInImage = convert(clampedSelf, to: image)
        cursorPosition = CGPoint(
            x: min(1, max(0, clampedInImage.x / image.bounds.width)),
            y: min(1, max(0, clampedInImage.y / image.bounds.height))
        )
        updateCursor()
        if let p = cursorPoint { send(p, buttons: 0, action: "Moved") }
    }
    private func panPicture(by delta: CGPoint) {
        let inset = scroll.contentInset
        let x = min(scroll.contentSize.width - scroll.bounds.width + inset.right, scroll.contentOffset.x - delta.x)
        let y = min(scroll.contentSize.height - scroll.bounds.height + inset.bottom, scroll.contentOffset.y - delta.y)
        scroll.contentOffset = CGPoint(x: max(-inset.left, x), y: max(-inset.top, y))
    }
    private func releaseDrag() {
        if dragging, let p = lastDragPoint { send(p, buttons: 0, action: "LeftUp") }
        dragging = false
        lastDragPoint = nil
        setDragRingVisible(false, animated: true)
    }
    @objc private func mouseDrag(_ gesture: UILongPressGestureRecognizer) {
        handleDrag(gesture.state, point: point(gesture, clamp: dragging))
    }
    private func sendScroll(_ delta: CGPoint, phase: String) {
        model?.input(["kind": "scroll", "dx": -delta.x / 4, "dy": -delta.y / 4, "phase": phase])
    }
    @objc private func mouseScroll(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        switch gesture.state {
        case .began:
            let location = gesture.location(in: self)
            let anchor = pointerHover.state == .began || pointerHover.state == .changed
                ? pointerHover.location(in: self)
                : CGPoint(x: location.x - delta.x, y: location.y - delta.y)
            if let p = point(at: anchor, clamp: true) { send(p, buttons: 0, action: "Moved") }
            sendScroll(delta, phase: "Began")
        case .changed:
            sendScroll(delta, phase: "Changed")
        case .ended, .cancelled:
            sendScroll(delta, phase: "Ended")
        default: break
        }
        gesture.setTranslation(.zero, in: self)
    }
    private func handleDrag(_ state: UIGestureRecognizer.State, point p: CGPoint?) {
        switch state {
        case .began:
            guard let p else { return }
            dragging = true; lastDragPoint = p
            if touchMode == .direct {
                send(p, buttons: 0, action: "Moved")
            }
            send(p, buttons: 1, action: "LeftDown")
            setDragRingVisible(true, animated: true)
        case .changed:
            guard dragging, let p else { return }
            lastDragPoint = p; send(p, buttons: 1, action: "LeftDragged")
        case .ended, .cancelled, .failed:
            lastDragPoint = p ?? lastDragPoint
            releaseDrag()
        default: break
        }
    }
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive event: UIEvent) -> Bool {
        gestureRecognizer != mousePress || event.buttonMask == .primary
    }
    @objc private func hover(_ gesture: UIHoverGestureRecognizer) {
        guard gesture.state == .began || gesture.state == .changed,
              !dragging, let p = point(gesture), remoteSize != .zero else { return }
        cursorPosition = CGPoint(x: p.x / remoteSize.width, y: p.y / remoteSize.height)
        updateCursor()
        send(p, buttons: 0, action: "Moved")
    }
}
