import SwiftUI
import UIKit
import Metal
import CoreVideo
import CoreImage

struct RemoteCanvas: UIViewRepresentable {
    let model: ControllerModel
    @Binding var keyboard: Bool
    @Binding var modifiers: Int
    var touchMode: TouchMode = .direct
    var fitRequest = 0
    var typingViewport: CGRect?
    var keyboardFocusAllowed = true
    var onWindowSizeChange: (CGSize) -> Void = { _ in }
    var onKeyboardFrameChange: (CGRect) -> Void = { _ in }
    func makeUIView(context: Context) -> CanvasView {
        let view = CanvasView()
        view.model = model
        return view
    }
    func updateUIView(_ view: CanvasView, context: Context) {
        view.setConnected(model.ready)
        view.hostOS = model.hostOS
        view.modifiers = modifiers
        view.touchMode = touchMode
        view.fitRequest = fitRequest
        view.typingViewport = typingViewport
        view.onWindowSizeChange = onWindowSizeChange
        view.onKeyboardFrameChange = onKeyboardFrameChange
        view.keyboard.additionalModifiers = modifiers
        view.keyboard.dismiss = { keyboard = false }
        view.keyboard.wantsKeyboard = keyboard && model.ready && keyboardFocusAllowed
        if view.keyboard.wantsKeyboard && !view.keyboard.isFirstResponder && view.window?.isKeyWindow == true {
            view.keyboard.becomeFirstResponder()
        }
        if !view.keyboard.wantsKeyboard && view.keyboard.isFirstResponder { _ = view.keyboard.resignFirstResponder() }
        model.onFrame = { [weak view] image in view?.show(image) }
        model.onSurface = { [weak view] surface, pts, generation in view?.show(surface, pts:pts, generation:generation) }
        model.onCursor = { [weak view] update in view?.applyCursor(update) }
    }
    static func dismantleUIView(_ uiView: CanvasView, coordinator: ()) {
        uiView.onWindowSizeChange = nil
        uiView.onKeyboardFrameChange = nil
        _ = uiView.keyboard.resignFirstResponder()
        uiView.model?.onFrame = nil
        uiView.model?.onSurface = nil
        uiView.model?.onCursor = nil
    }
}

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
            releaseDrag()
            updateCursor()
            syncTouchOverlay()
        }
    }
    var fitRequest = 0 {
        didSet { if oldValue != fitRequest { scroll.setZoomScale(1, animated: false); centerImage() } }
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
    private(set) var cursorAppearance = RemoteCursorRenderer.defaultCursor(for: .macOS)
    private var usingDynamicCursor = false
    private var remoteCursorHidden = false
    // Store a fraction of the desktop so an adaptive stream resize keeps the target.
    private var cursorPosition = CGPoint(x: 0.5, y: 0.5)
    private var previousDragLocation = CGPoint.zero
    private let pinch = UIPinchGestureRecognizer()
    private var pinchAnchor = CGPoint.zero
    private var initialZoom: CGFloat = 1
    private let mousePress = UILongPressGestureRecognizer()
    private let wheelPan = UIPanGestureRecognizer()
    private var wheelActive = false
    let keyboard = RemoteKeyboard()
    private let scroll = UIScrollView()
    private let image = RemoteVideoView()
    private let nativeOverlay = NativeTouchOverlay()
    private var remoteSize = CGSize.zero
    private var dragging = false
    private var lastDragPoint: CGPoint?
    private var connected = false

    func setConnected(_ value: Bool) {
        guard value != connected else { return }
        connected = value
        if !value {
            dragging = false; lastDragPoint = nil; wheelActive = false
            lastClick = nil; centerBeforeTyping = nil; fitsTypingArea = false
            cursorPosition = CGPoint(x: 0.5, y: 0.5); cursor.isHidden = true
            usingDynamicCursor = false; remoteCursorHidden = false
            applyDefaultCursor()
            image.image = nil; remoteSize = .zero
            scroll.zoomScale = 1
        }
        syncTouchOverlay()
    }
    private func syncTouchOverlay() {
        let active = connected && touchMode == .nativeTouch
        if !active {
            nativeOverlay.cancelActiveTouches()
        }
        nativeOverlay.isHidden = !active
        scroll.panGestureRecognizer.isEnabled = !active
    }

    override init(frame: CGRect) {
        super.init(frame:frame)
        backgroundColor = .black
        scroll.accessibilityIdentifier = "remoteViewport"
        scroll.delegate = self; scroll.minimumZoomScale = 1; scroll.maximumZoomScale = 4
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.bounces = false; scroll.bouncesZoom = false; scroll.panGestureRecognizer.minimumNumberOfTouches = 3
        scroll.showsHorizontalScrollIndicator = false; scroll.showsVerticalScrollIndicator = false
        addSubview(scroll); scroll.addSubview(image)
        nativeOverlay.imageView = image
        nativeOverlay.model = model
        addSubview(nativeOverlay)
        cursor.contentMode = .scaleToFill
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
        let finger = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        // Local zoom has its own recognizer because the scroll view reserves
        // its native pan for three fingers. Anchor the desktop under the pinch.
        scroll.pinchGestureRecognizer?.isEnabled = false
        pinch.allowedTouchTypes = finger
        pinch.addTarget(self, action: #selector(zoom(_:)))
        scroll.addGestureRecognizer(pinch)
        let pointer = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
        let tap = UITapGestureRecognizer(target: self, action: #selector(tap(_:)))
        tap.allowedTouchTypes = finger
        scroll.addGestureRecognizer(tap)
        let right = UITapGestureRecognizer(target: self, action: #selector(rightTap(_:)))
        right.allowedTouchTypes = finger
        right.numberOfTouchesRequired = 2
        scroll.addGestureRecognizer(right)
        tap.require(toFail: right)

        let hold = UILongPressGestureRecognizer(target: self, action: #selector(drag(_:)))
        hold.allowedTouchTypes = finger
        hold.minimumPressDuration = 0.35
        scroll.addGestureRecognizer(hold)
        tap.require(toFail: hold)
        let motion = UIPanGestureRecognizer(target: self, action: #selector(moveFinger(_:)))
        motion.allowedTouchTypes = finger
        motion.maximumNumberOfTouches = 1
        motion.require(toFail: hold)
        scroll.addGestureRecognizer(motion)

        wheelPan.addTarget(self, action: #selector(wheel(_:)))
        wheelPan.allowedTouchTypes = finger
        wheelPan.minimumNumberOfTouches = 2
        wheelPan.maximumNumberOfTouches = 2
        wheelPan.delegate = self
        scroll.addGestureRecognizer(wheelPan)
        image.addGestureRecognizer(UIHoverGestureRecognizer(target: self, action: #selector(hover(_:))))
        mousePress.addTarget(self, action: #selector(mouseDrag(_:)))
        mousePress.allowedTouchTypes = pointer
        mousePress.delegate = self
        mousePress.minimumPressDuration = 0
        image.addGestureRecognizer(mousePress)
        let secondaryClick = UITapGestureRecognizer(target: self, action: #selector(secondaryClick(_:)))
        secondaryClick.allowedTouchTypes = pointer
        secondaryClick.buttonMaskRequired = .secondary
        image.addGestureRecognizer(secondaryClick)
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
        nativeOverlay.frame = bounds
        reportWindowSize()
        layoutViewport()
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
        guard !viewport.isEmpty else { scroll.isHidden = true; cursor.isHidden = true; return }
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
        return CGPoint(x: min(1, max(0, point.x / image.bounds.width)),
                       y: min(1, max(0, point.y / image.bounds.height)))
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
    static func displaySize(remoteSize: CGSize, viewport: CGSize) -> CGSize {
        guard remoteSize.width > 0, remoteSize.height > 0, viewport.width > 0, viewport.height > 0 else { return .zero }
        let scale = min(viewport.width / remoteSize.width, viewport.height / remoteSize.height)
        return CGSize(width: remoteSize.width * scale, height: remoteSize.height * scale)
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
    private func updateCursor() {
        cursor.isHidden = !connected || touchMode != .trackpad || remoteSize == .zero || remoteCursorHidden
        guard !cursor.isHidden else { return }
        let tip = image.convert(CGPoint(x: cursorPosition.x * image.bounds.width,
                                        y: cursorPosition.y * image.bounds.height), to: self)
        cursor.isHidden = !scroll.frame.contains(tip) || scroll.isHidden
        cursor.frame = CGRect(
            x: tip.x - cursorAppearance.hotspot.x,
            y: tip.y - cursorAppearance.hotspot.y,
            width: cursorAppearance.size.width,
            height: cursorAppearance.size.height
        )
    }
    private func moveCursor(by delta: CGPoint) {
        let size = image.frame.size
        guard size.width > 0, size.height > 0 else { return }
        cursorPosition.x = min(1, max(0, cursorPosition.x + delta.x / size.width))
        cursorPosition.y = min(1, max(0, cursorPosition.y + delta.y / size.height))
        let location = image.convert(CGPoint(x: cursorPosition.x * image.bounds.width,
                                             y: cursorPosition.y * image.bounds.height), to: scroll)
        scroll.scrollRectToVisible(CGRect(x: location.x - 14, y: location.y - 14, width: 28, height: 28), animated: false)
        updateCursor()
    }
    static func remotePoint(_ point:CGPoint, imageSize:CGSize, remoteSize:CGSize) -> CGPoint? {
        guard imageSize.width > 0, imageSize.height > 0, remoteSize.width > 0, remoteSize.height > 0,
            point.x.isFinite, point.y.isFinite else { return nil }
        return CGPoint(x:min(max(0,point.x / imageSize.width * remoteSize.width),remoteSize.width-1),
            y:min(max(0,point.y / imageSize.height * remoteSize.height),remoteSize.height-1))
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
    @objc private func tap(_ gesture: UITapGestureRecognizer) {
        click(at: touchMode == .trackpad ? cursorPoint : point(gesture), secondary: false)
    }
    @objc private func rightTap(_ gesture: UITapGestureRecognizer) {
        click(at: touchMode == .trackpad ? cursorPoint : point(gesture), secondary: true)
    }
    @objc private func secondaryClick(_ gesture: UITapGestureRecognizer) {
        click(at: point(gesture), secondary: true)
    }
    @objc private func moveFinger(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        if touchMode == .trackpad {
            moveCursor(by: delta)
            if let p = cursorPoint { send(p, buttons: 0, action: "Moved") }
        } else if scroll.zoomScale > 1 || typingViewport != nil {
            panPicture(by: delta)
        }
    }
    private func panPicture(by delta: CGPoint) {
        let inset = scroll.contentInset
        let x = min(scroll.contentSize.width - scroll.bounds.width + inset.right, scroll.contentOffset.x - delta.x)
        let y = min(scroll.contentSize.height - scroll.bounds.height + inset.bottom, scroll.contentOffset.y - delta.y)
        scroll.contentOffset = CGPoint(x: max(-inset.left, x), y: max(-inset.top, y))
    }
    @objc private func zoom(_ gesture: UIPinchGestureRecognizer) {
        guard remoteSize != .zero else { return }
        switch gesture.state {
        case .began:
            initialZoom = scroll.zoomScale
            pinchAnchor = gesture.location(in: image)
        case .changed:
            let scale = min(scroll.maximumZoomScale, max(scroll.minimumZoomScale, initialZoom * gesture.scale))
            scroll.setZoomScale(scale, animated: false)
            let anchor = image.convert(pinchAnchor, to: self)
            let fingers = gesture.location(in: self)
            panPicture(by: CGPoint(x: fingers.x - anchor.x, y: fingers.y - anchor.y))
        default: break
        }
    }
    private func releaseDrag() {
        if dragging, let p = lastDragPoint { send(p, buttons: 0, action: "LeftUp") }
        dragging = false
        lastDragPoint = nil
    }
    @objc private func drag(_ gesture: UILongPressGestureRecognizer) {
        let location = gesture.location(in: self)
        if touchMode == .trackpad && dragging && gesture.state == .changed {
            moveCursor(by: CGPoint(x: location.x - previousDragLocation.x, y: location.y - previousDragLocation.y))
        }
        previousDragLocation = location
        let p = touchMode == .trackpad ? cursorPoint : point(gesture, clamp: dragging)
        handleDrag(gesture.state, point: p)
    }
    @objc private func mouseDrag(_ gesture: UILongPressGestureRecognizer) {
        handleDrag(gesture.state, point: point(gesture, clamp: dragging))
    }
    private func handleDrag(_ state: UIGestureRecognizer.State, point p: CGPoint?) {
        switch state {
        case .began:
            guard let p else { return }
            dragging = true; lastDragPoint = p; send(p, buttons: 1, action: "LeftDown")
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
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        gestureRecognizer == wheelPan && other == pinch
    }
    @objc private func wheel(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        let pinching = pinch.state == .began || pinch.state == .changed
        if gesture.state == .ended || gesture.state == .cancelled || pinching {
            if wheelActive { model?.input(["kind": "scroll", "dx": 0, "dy": 0, "phase": "Ended"]) }
            wheelActive = false
        } else if gesture.state == .began || gesture.state == .changed {
            model?.input(["kind": "scroll", "dx": -delta.x / 4, "dy": -delta.y / 4,
                          "phase": wheelActive ? "Changed" : "Began"])
            wheelActive = true
        }
    }
    @objc private func hover(_ gesture: UIHoverGestureRecognizer) {
        guard !dragging, let p = point(gesture), remoteSize != .zero else { return }
        cursorPosition = CGPoint(x: p.x / remoteSize.width, y: p.y / remoteSize.height)
        updateCursor()
        send(p, buttons: 0, action: "Moved")
    }
}

/// Direct BGRA video presentation, keeping decoder surfaces on the GPU path.
// Immutable CoreVideo references may be retained/released on Metal's completion
// queue; their contents are never mutated by the presentation layer.
private final class VideoResources: @unchecked Sendable {
    let buffer: CVPixelBuffer
    let texture: CVMetalTexture
    init(_ buffer: CVPixelBuffer, _ texture: CVMetalTexture) {
        self.buffer = buffer; self.texture = texture
    }
}

/// The UIImage child remains available for CPU codecs and VNC/RDP.
@MainActor
private final class RemoteVideoView: UIView {
    private let fallback = UIImageView()
    private let video = CAMetalLayer()
    private let device = MTLCreateSystemDefaultDevice()
    private var queue: MTLCommandQueue?
    private var cache: CVMetalTextureCache?
    private var pipeline: MTLRenderPipelineState?
    private let inFlight = DispatchSemaphore(value:2)
    private let fallbackContext = CIContext()
    var image: UIImage? {
        get { fallback.image }
        set { fallback.image = newValue; fallback.isHidden = false; video.isHidden = true }
    }
    override init(frame: CGRect) {
        super.init(frame:frame)
        addSubview(fallback); layer.addSublayer(video)
        fallback.contentMode = .scaleToFill
        video.isHidden = true; video.pixelFormat = .bgra8Unorm
        video.framebufferOnly = true; video.maximumDrawableCount = 3
        guard let device else { return }
        video.device = device; queue = device.makeCommandQueue()
        guard CVMetalTextureCacheCreate(nil, nil, device, nil, &cache) == kCVReturnSuccess else { return }
        let shader = """
        #include <metal_stdlib>
        using namespace metal;
        struct V { float4 position [[position]]; float2 uv; };
        vertex V video_vertex(uint id [[vertex_id]]) {
            float2 p[4] = {float2(-1,1),float2(-1,-1),float2(1,1),float2(1,-1)};
            float2 t[4] = {float2(0,0),float2(0,1),float2(1,0),float2(1,1)};
            return {float4(p[id],0,1),t[id]};
        }
        fragment float4 video_fragment(V v [[stage_in]], texture2d<float> image [[texture(0)]]) {
            constexpr sampler s(filter::linear); return float4(image.sample(s,v.uv).rgb,1);
        }
        """
        do {
            let library = try device.makeLibrary(source:shader, options:nil)
            let descriptor = MTLRenderPipelineDescriptor()
            descriptor.vertexFunction = library.makeFunction(name:"video_vertex")
            descriptor.fragmentFunction = library.makeFunction(name:"video_fragment")
            descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
            pipeline = try device.makeRenderPipelineState(descriptor:descriptor)
        } catch { NSLog("Removent native video unavailable: %@", error.localizedDescription) }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func layoutSubviews() {
        super.layoutSubviews()
        fallback.frame = bounds
        CATransaction.begin(); CATransaction.setDisableActions(true)
        video.frame = bounds
        let scale = traitCollection.displayScale
        video.drawableSize = CGSize(width:max(1,bounds.width * scale), height:max(1,bounds.height * scale))
        CATransaction.commit()
    }
    func show(_ pixelBuffer: CVPixelBuffer, presented: @escaping @MainActor @Sendable (CFTimeInterval) -> Void) {
        layoutIfNeeded()
        guard let queue, let cache, let pipeline else { showFallback(pixelBuffer); return }
        guard inFlight.wait(timeout:.now()) == .success else { return }
        let permit = inFlight
        var texture: CVMetalTexture?
        let status = CVMetalTextureCacheCreateTextureFromImage(nil, cache, pixelBuffer, nil,
            .bgra8Unorm, CVPixelBufferGetWidth(pixelBuffer), CVPixelBufferGetHeight(pixelBuffer), 0, &texture)
        guard status == kCVReturnSuccess, let texture, let input = CVMetalTextureGetTexture(texture),
            let drawable = video.nextDrawable(), let commands = queue.makeCommandBuffer() else {
            permit.signal(); showFallback(pixelBuffer); return
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        guard let encoder = commands.makeRenderCommandEncoder(descriptor:pass) else { permit.signal(); return }
        encoder.setRenderPipelineState(pipeline); encoder.setFragmentTexture(input, index:0)
        encoder.drawPrimitives(type:.triangleStrip, vertexStart:0, vertexCount:4)
        encoder.endEncoding()
        let resources = VideoResources(pixelBuffer, texture)
        commands.addCompletedHandler { [resources] _ in
            withExtendedLifetime(resources) { _ = permit.signal() }
        }
        // The simulator SDK omits presentation timing. Never substitute GPU
        // command completion and report it as physical display completion.
        #if !targetEnvironment(simulator)
        drawable.addPresentedHandler { drawable in
            let at = drawable.presentedTime
            DispatchQueue.main.async { presented(at) }
        }
        #endif
        fallback.isHidden = true; video.isHidden = false
        commands.present(drawable); commands.commit()
    }
    private func showFallback(_ buffer: CVPixelBuffer) {
        let input = CIImage(cvPixelBuffer:buffer)
        if let cg = fallbackContext.createCGImage(input, from:input.extent) { image = UIImage(cgImage:cg) }
    }
}
