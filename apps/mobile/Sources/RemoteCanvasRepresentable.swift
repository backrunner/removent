import SwiftUI
import UIKit

struct RemoteCanvas: UIViewRepresentable {
    let model: ControllerModel
    @Binding var keyboard: SessionKeyboard
    let automaticKeyboard: Bool
    let focusSubscription: UUID?
    @Binding var modifiers: Int
    var touchMode: TouchMode = .direct
    var fitRequest = 0
    var typingViewport: CGRect?
    var inputAllowed = true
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
        view.setInputAllowed(inputAllowed && model.ready)
        view.fitRequest = fitRequest
        view.typingViewport = typingViewport
        view.focusSubscription = focusSubscription
        view.onWindowSizeChange = onWindowSizeChange
        view.onKeyboardFrameChange = onKeyboardFrameChange
        view.keyboard.additionalModifiers = modifiers
        view.keyboard.dismiss = { keyboard.userDismissed() }
        view.onTargetSelected = { keyboard.selectedTarget() }
        view.onTextFocus = { focus in
            if automaticKeyboard { keyboard.focusChanged(focus) }
        }
        view.keyboard.wantsKeyboard = keyboard.visible && model.ready && inputAllowed
        if view.keyboard.wantsKeyboard && !view.keyboard.isFirstResponder && view.window?.isKeyWindow == true {
            view.keyboard.becomeFirstResponder()
        }
        if !view.keyboard.wantsKeyboard && view.keyboard.isFirstResponder { _ = view.keyboard.resignFirstResponder() }
        model.onFrame = { [weak view] image in view?.show(image) }
        model.onSurface = { [weak view] surface, pts, generation in view?.show(surface, pts: pts, generation: generation) }
        model.onCursor = { [weak view] update in view?.applyCursor(update) }
        model.onTextFocus = { [weak view] focus in view?.applyTextFocus(focus) }
    }
    static func dismantleUIView(_ uiView: CanvasView, coordinator: ()) {
        uiView.setInputAllowed(false)
        uiView.focusSubscription = nil
        uiView.onWindowSizeChange = nil
        uiView.onKeyboardFrameChange = nil
        uiView.keyboard.wantsKeyboard = false
        _ = uiView.keyboard.resignFirstResponder()
        uiView.model?.onFrame = nil
        uiView.model?.onSurface = nil
        uiView.model?.onCursor = nil
        uiView.model?.onTextFocus = nil
    }
}
