import UIKit

struct CanvasViewportState {
    var lastCanvasSize = CGSize.zero
    var lastClick: CGPoint?
    var focusedBounds: CGRect?
    var pendingBlur: Task<Void, Never>?
    var revealTarget = false
    var centerBeforeTyping: CGPoint?
    enum TypingScale { case original, overview, userFit }
    var typingScale = TypingScale.original
    var fitsTypingArea: Bool { typingScale != .original }
}

extension CanvasView {
    func layoutViewport() {
        guard !bounds.isEmpty else { return }
        let viewport = typingViewport.map { bounds.intersection($0) } ?? bounds
        guard !viewport.isEmpty else { scroll.isHidden = true; cursor.isHidden = true; dragRing.isHidden = true; return }
        scroll.isHidden = false
        let resized = viewportState.lastCanvasSize != bounds.size
        // A late focus report can replace the temporary overview, but must
        // respect an explicit Fit to screen request or a pinch.
        let restoreScale = viewportState.typingScale == .overview && viewportState.focusedBounds != nil && scroll.zoomScale == 1
        defer { viewportState.revealTarget = false }
        guard resized || restoreScale || scroll.frame != viewport || (viewportState.centerBeforeTyping != nil) != (typingViewport != nil) else {
            if viewportState.revealTarget && typingViewport != nil { revealTypingTarget() }
            return
        }

        let center = pictureCenter()
        let previouslyFitTypingArea = viewportState.fitsTypingArea
        let target = viewportState.centerBeforeTyping ?? center
        if typingViewport != nil {
            if viewportState.centerBeforeTyping == nil {
                viewportState.centerBeforeTyping = center
                // An already-focused remote field (such as a Mac unlock prompt)
                // has no local click location. Keep the entire fitted desktop visible.
                viewportState.typingScale = typingTarget == nil && scroll.zoomScale == 1 ? .overview : .original
            }
            if restoreScale { viewportState.typingScale = .original }
        } else {
            viewportState.centerBeforeTyping = nil
            viewportState.typingScale = .original
        }
        let refit = resized || viewportState.fitsTypingArea || previouslyFitTypingArea
        let zoom = previouslyFitTypingArea && !viewportState.fitsTypingArea ? 1 : scroll.zoomScale
        if refit { scroll.setZoomScale(1, animated: false) }
        scroll.frame = viewport
        viewportState.lastCanvasSize = bounds.size
        if refit {
            fit()
            scroll.setZoomScale(zoom, animated: false)
        }
        centerImage()
        // Resolve oversized editor bounds against the new viewport and zoom.
        centerPicture(on: typingViewport == nil ? target : (typingTarget ?? center))
        updateCursor()
    }

    /// Only primary clicks and completed single-finger taps can be an input
    /// target. Hover, secondary clicks and remote scrolling don't steal it.
    func selectTarget(_ point: CGPoint) {
        viewportState.lastClick = point
        viewportState.focusedBounds = nil
        viewportState.pendingBlur?.cancel()
        onTargetSelected?()
        viewportState.revealTarget = true
        setNeedsLayout()
    }

    func applyTextFocus(_ focus: RemoteTextFocus) {
        guard connected, let subscription = focusSubscription else { return }
        viewportState.pendingBlur?.cancel()
        switch focus {
        case .active(let bounds):
            if bounds != viewportState.focusedBounds {
                viewportState.focusedBounds = bounds
                viewportState.revealTarget = true
                setNeedsLayout()
            }
            onTextFocus?(focus)
        case .inactive:
            // A field-to-field transition can briefly have no focused control.
            viewportState.pendingBlur = Task { @MainActor [weak self] in
                do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                guard !Task.isCancelled, let self, self.connected, self.focusSubscription == subscription else { return }
                self.viewportState.focusedBounds = nil
                self.onTextFocus?(.inactive)
            }
        }
    }

    private var typingTarget: CGPoint? {
        guard let rect = viewportState.focusedBounds else { return viewportState.lastClick }
        if let lastClick = viewportState.lastClick, rect.contains(lastClick) {
            // A large editor may fill most of the remote screen. Keep the
            // selected line in view when only the editor bounds are available.
            return CGPoint(x: rect.width * image.frame.width > scroll.bounds.width ? lastClick.x : rect.midX,
                           y: rect.height * image.frame.height > scroll.bounds.height ? lastClick.y : rect.midY)
        }
        return CGPoint(x: rect.midX, y: rect.midY)
    }

    private func revealTypingTarget() {
        guard let target = typingTarget else { return }
        let point = image.convert(CGPoint(x: target.x * image.bounds.width, y: target.y * image.bounds.height), to: self)
        let visible = scroll.frame
        // Leave a little context around the field. Only move an axis when
        // necessary, so typing and cursor motion don't continually recenter it.
        func shift(_ position: CGFloat, _ center: CGFloat, _ length: CGFloat, _ field: CGFloat) -> CGFloat {
            let margin = field > length ? min(18, length / 3) : min(length / 2, max(18, field / 2 + 6))
            return abs(position - center) > length / 2 - margin ? center - position : 0
        }
        let dx = shift(point.x, visible.midX, visible.width, (viewportState.focusedBounds?.width ?? 0) * image.frame.width)
        let dy = shift(point.y, visible.midY, visible.height, (viewportState.focusedBounds?.height ?? 0) * image.frame.height)
        if dx != 0 || dy != 0 { panPicture(by: CGPoint(x: dx, y: dy)) }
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

    func fit() {
        let fitted = Self.displaySize(remoteSize: remoteSize, viewport: viewportState.fitsTypingArea ? scroll.bounds.size : bounds.size)
        guard fitted != .zero else { return }
        image.frame = CGRect(origin: .zero, size: fitted)
        scroll.contentSize = fitted
        centerImage()
        centerPicture(on: typingViewport == nil ? CGPoint(x: 0.5, y: 0.5) : typingTarget ?? CGPoint(x: 0.5, y: 0.5))
        updateCursor()
    }
    func fitToScreen() {
        viewportState.lastClick = nil
        viewportState.focusedBounds = nil
        viewportState.centerBeforeTyping = typingViewport == nil ? nil : CGPoint(x: 0.5, y: 0.5)
        scroll.setZoomScale(1, animated: false)
        viewportState.typingScale = typingViewport == nil ? .original : .userFit
        fit()
    }
    func centerImage() {
        let x = max(0, (scroll.bounds.width - image.frame.width) / 2)
        let y = max(0, (scroll.bounds.height - image.frame.height) / 2)
        scroll.contentInset = UIEdgeInsets(top: y, left: x, bottom: y, right: x)
    }

    func panPicture(by delta: CGPoint) {
        let inset = scroll.contentInset
        let x = min(scroll.contentSize.width - scroll.bounds.width + inset.right, scroll.contentOffset.x - delta.x)
        let y = min(scroll.contentSize.height - scroll.bounds.height + inset.bottom, scroll.contentOffset.y - delta.y)
        scroll.contentOffset = CGPoint(x: max(-inset.left, x), y: max(-inset.top, y))
    }
}
