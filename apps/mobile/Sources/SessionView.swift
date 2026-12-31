import SwiftUI

struct SessionView: View {
    @ObservedObject var model: ControllerModel
    var editConnection: (ConnectionEditor) -> Void
    @AppStorage("touchMode") private var touchMode = TouchMode.direct
    @State private var sessionTouchMode: TouchMode?
    @State private var fitRequest = 0
    @AppStorage("automaticRemoteKeyboard") private var automaticKeyboard = false
    @AppStorage("keepRemoteInputVisible") private var keepInputVisible = true
    @State private var keyboardState = SessionKeyboard.hidden
    @State private var game = GameMode()
    @AppStorage("gamepadSwapped") private var swapGamepad = false
    @AppStorage("gamepadOpacity") private var gamepadOpacity = 0.85
    @State private var fnKeys = false
    @State private var stats = false
    @State private var certificateAlertPresented = false
    @State private var certificateAlert: CertificatePrompt?
    @State private var modifiers = 0
    @State private var clipboardText = ""
    @State private var actions = false
    @State private var actionsPresented = false
    @State private var controlsVisible = true
    @State private var scrollingShortcuts = false
    @State private var activity = UUID()
    @State private var shortcutsHeight: CGFloat = 0
    @State private var keyboardFrame = CGRect.zero
    @State private var windowSize = CGSize.zero
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    private var keyboard: Bool { keyboardState.visible }
    private var inputAllowed: Bool {
        scenePhase == .active && model.ready && !model.recovering && !model.networkOverlay
            && !actions && !actionsPresented
    }
    private var activeGame: GamepadConfiguration? {
        guard game.enabled, !keyboard, inputAllowed, !model.isBackgrounded, let session = model.gamepadSession,
              game.route != .native || model.supportsGamepad,
              game.route != .monitor || model.supportsLocalGamepad else { return nil }
        return GamepadConfiguration(session: session, route: game.route,
                                    mirror: model.supportsLocalGamepad && (game.mirror || game.route == .monitor))
    }
    private var focusSubscription: UUID? {
        guard inputAllowed, keyboardState.needsTextFocus(automatic: automaticKeyboard && !game.enabled, keepVisible: keepInputVisible) else { return nil }
        return model.textFocusSession
    }

    var body: some View {
        NavigationStack {
            GeometryReader { safeGeometry in
                GeometryReader { geometry in
                    // The actual window stays full-sized when UIKit changes its
                    // keyboard/home-indicator insets, but follows real rotation
                    // and iPad window resizing, including hardware keyboard use.
                    let viewport = Self.viewportSize(available: geometry.size, window: windowSize, ready: model.ready)
                    let frame = CGRect(origin: .zero, size: viewport)
                    let gameInsets = game.enabled && (game.showControls || game.route == .monitor) && !keyboard && model.ready
                        ? PadControl.pictureInsets(in: viewport, safe: safeGeometry.safeAreaInsets, picture: model.frameSize)
                        : EdgeInsets()
                    let overlap = keyboard && model.ready ? frame.intersection(keyboardFrame) : .null
                    let basePadding = safeGeometry.safeAreaInsets.bottom + 8
                    let coversShortcuts = !overlap.isEmpty && overlap.maxY > frame.maxY - basePadding - shortcutsHeight
                    let bottomPadding = coversShortcuts ? max(basePadding, frame.maxY - overlap.minY + 8) : basePadding
                    let visible = CGRect(x: frame.minX + safeGeometry.safeAreaInsets.leading,
                                         y: frame.minY + safeGeometry.safeAreaInsets.top,
                                         width: max(1, frame.width - safeGeometry.safeAreaInsets.leading - safeGeometry.safeAreaInsets.trailing),
                                         height: max(1, frame.height - safeGeometry.safeAreaInsets.top - bottomPadding - shortcutsHeight - 4))
                    // Even with a hardware keyboard the shortcut row occupies part of the picture.
                    let typingViewport = keyboard && model.ready && keepInputVisible
                        ? Self.uncoveredArea(in: visible, avoiding: overlap) : nil

                    ZStack(alignment: .topLeading) {
                        RemoteCanvas(model: model, keyboard: $keyboardState, automaticKeyboard: automaticKeyboard && !game.enabled,
                                     focusSubscription: focusSubscription, modifiers: $modifiers,
                                     touchMode: effectiveTouchMode, fitRequest: fitRequest, typingViewport: typingViewport,
                                     inputAllowed: inputAllowed && !(game.enabled && game.route == .monitor),
                                     onWindowSizeChange: { windowSize = $0 },
                                     onKeyboardFrameChange: { keyboardFrame = $0 })
                            .frame(width: viewport.width, height: viewport.height - gameInsets.top - gameInsets.bottom)
                            .padding(gameInsets)
                            .accessibilityIdentifier("remoteCanvas")
                            .accessibilityLabel(L("Remote desktop", "远程桌面"))
                            .accessibilityValue("\(model.receivedFrames)")
                            .accessibilityHidden(!model.ready || model.networkOverlay)
                        if !model.ready && !model.networkOverlay {
                            if model.needsPIN {
                                SessionAuthentication(model: model).id(model.authenticationMode)
                            } else {
                                connectionState
                            }
                        }
                        if model.ready && !model.networkOverlay && (stats || model.error != nil) {
                            VStack(alignment: .leading, spacing: 8) {
                                if stats {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text("\(Int(model.frameSize.width)) × \(Int(model.frameSize.height))")
                                        HStack(spacing: 8) {
                                            Text("\(model.fps) fps")
                                            Text(model.codec).padding(.horizontal, 6).padding(.vertical, 2)
                                                .background(.thinMaterial, in: Capsule())
                                        }
                                        Text("\(model.receivedFrames) \(L("frames", "帧"))")
                                    }.font(.caption.monospacedDigit())
                                }
                                if let error = model.error {
                                    HStack(alignment: .top) {
                                        Label(error, systemImage: "exclamationmark.circle").font(.footnote)
                                        Button { model.error = nil } label: {
                                            Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
                                        }.accessibilityLabel(L("Dismiss", "关闭提示"))
                                    }
                                }
                            }
                            .padding(12).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                            .padding(12).padding(.top, model.ready ? safeGeometry.safeAreaInsets.top + 64 : 0)
                        }
                        if model.ready && game.enabled && !keyboard && !model.networkOverlay {
                            gameControls
                                .padding(.horizontal, 8)
                                .padding(.vertical, 6)
                                .padding(safeGeometry.safeAreaInsets)
                                .allowsHitTesting(inputAllowed)
                        } else if model.ready && controlsVisible {
                            VStack {
                                if !keyboard { sessionHeader }
                                Spacer(minLength: 0)
                                VStack(spacing: 8) {
                                    if model.isMobileHost && !keyboard {
                                        MobileHostControls(model: model, onAction: revealControls)
                                            .onScrollPhaseChange(shortcutScrollChanged)
                                    }
                                    if fnKeys {
                                        functionKeyControls
                                    }
                                    controls
                                }
                                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { shortcutsHeight = $0 }
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.horizontal, max(12, max(safeGeometry.safeAreaInsets.leading, safeGeometry.safeAreaInsets.trailing)))
                            .padding(.top, safeGeometry.safeAreaInsets.top + 8)
                            .padding(.bottom, bottomPadding)
                            .allowsHitTesting(!model.networkOverlay)
                            .accessibilityHidden(model.networkOverlay)
                        } else if model.ready && !model.networkOverlay {
                            HStack(spacing: 0) {
                                keyboardButton
                                Button(action: revealControls) {
                                    Image(systemName: "chevron.down").frame(width: 44, height: 44).contentShape(Rectangle())
                                }
                                .accessibilityLabel(L("Show controls", "显示操作栏"))
                                .accessibilityIdentifier("showSessionControls")
                            }
                            .buttonStyle(.plain)
                            .modifier(SessionGlass())
                            .padding(.top, safeGeometry.safeAreaInsets.top + 8)
                            .padding(.trailing, max(12, safeGeometry.safeAreaInsets.trailing))
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                        }
                        if model.ready && model.reconnectingBanner && !model.networkOverlay {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small).tint(.white)
                                Text(L("Reconnecting…", "正在重新连接…"))
                                    .font(.subheadline.weight(.medium))
                            }
                            .padding(.horizontal, 14).padding(.vertical, 8)
                            .modifier(SessionGlass())
                            .padding(.top, safeGeometry.safeAreaInsets.top + 12)
                            .frame(maxWidth: .infinity, alignment: .top)
                            .accessibilityIdentifier("reconnectingBanner")
                        }
                        if model.networkOverlay {
                            networkRecovery
                                .padding(model.ready ? safeGeometry.safeAreaInsets : EdgeInsets())
                                .background(.black.opacity(0.75))
                        }
                    }
                    .frame(width: viewport.width, height: viewport.height, alignment: .topLeading)
                    .background(.black)
                }
                .ignoresSafeArea(.container, edges: model.ready ? .all : [])
            }
            .ignoresSafeArea(.keyboard, edges: model.ready ? .all : [])
            .navigationBarTitleDisplayMode(.inline)
            .toolbar(model.ready ? .hidden : .visible, for: .navigationBar)
            .toolbar {
                if !model.needsPIN {
                    ToolbarItem(placement: .topBarLeading) {
                        Button { model.disconnect() } label: { Image(systemName: "xmark") }
                            .accessibilityLabel(L("Disconnect", "断开连接"))
                            .accessibilityIdentifier("disconnectButton")
                    }
                }
                ToolbarItem(placement: .principal) {
                    Text(model.sessionTitle).font(.headline).lineLimit(1).truncationMode(.middle)
                }
            }
        }
        .ignoresSafeArea(.keyboard, edges: model.ready ? .all : [])
        .onChange(of: model.ready) { _, ready in
            if !ready {
                game = GameMode()
                scrollingShortcuts = false
                sessionTouchMode = nil
                keyboardState = .hidden; fnKeys = false; modifiers = 0; keyboardFrame = .zero
                actions = false
            }
            revealControls()
        }
        .onChange(of: model.recovering) { _, recovering in
            if recovering {
                keyboardState = .hidden; fnKeys = false; modifiers = 0; keyboardFrame = .zero
                actions = false
            }
        }
        .onChange(of: keyboard) { _, _ in scrollingShortcuts = false; revealControls() }
        .onChange(of: focusSubscription, initial: true) { _, session in
            model.watchTextInput(session != nil)
        }
        .onChange(of: game.enabled) { _, enabled in
            if enabled { keyboardState = .hidden; fnKeys = false; modifiers = 0 }
            revealControls()
        }
        .onChange(of: model.supportsGamepad) { _, supported in
            if !supported && game.route == .native { game = GameMode() }
        }
        .onChange(of: activeGame, initial: true) { _, config in model.configureGamepad(config) }
        .onDisappear { model.gameInput.stop(); model.watchTextInput(false) }
        .onChange(of: automaticKeyboard) { keyboardState.automaticChanged() }
        .onChange(of: fnKeys) { _, _ in scrollingShortcuts = false; revealControls() }
        .onChange(of: windowSize) {
            // A rotation or window resize moves every target. Allow a full idle
            // interval to reach them without reopening controls the user hid.
            if controlsVisible && model.ready { activity = UUID() }
        }
        .onChange(of: actions) { _, value in
            if value { actionsPresented = true }
            revealControls()
        }
        .onReceive(NotificationCenter.default.publisher(for: UIAccessibility.voiceOverStatusDidChangeNotification)) { _ in revealControls() }
        .onReceive(NotificationCenter.default.publisher(for: UIAccessibility.switchControlStatusDidChangeNotification)) { _ in revealControls() }
        .task(id: activity) {
            guard canHideControls else { return }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            guard !Task.isCancelled, canHideControls else { return }
            hideControls()
        }
        .task(id: model.certificatePrompt?.id) {
            certificateAlertPresented = false
            guard let prompt = model.certificatePrompt else { return }
            // Allow the preceding relay alert to finish dismissing before the
            // computer confirmation appears. Its actions retain their own ID.
            do { try await Task.sleep(for: .milliseconds(350)) } catch { return }
            guard !Task.isCancelled, model.certificatePrompt?.id == prompt.id else { return }
            certificateAlert = prompt
            certificateAlertPresented = true
        }
        .alert(certificateAlert?.relay == true ? L("Trust this relay?", "信任此中继？") : L("Trust this computer?", "信任此电脑？"),
               isPresented: $certificateAlertPresented, presenting: certificateAlert) { prompt in
            Button(L("Cancel", "取消"), role: .cancel) { model.confirmCertificate(false, promptID:prompt.id) }
            Button(L("Trust and connect", "信任并连接")) { model.confirmCertificate(true, promptID:prompt.id) }
        } message: { prompt in
            Text(prompt.destination + "\n\n" + L("This is your first connection. Confirm this is the destination you want to trust. Its identity will be remembered for future connections.", "这是首次连接，请确认这是您要连接的目标。确认后将记住其身份，后续连接会自动核验。"))
        }
        .sheet(isPresented: $actions, onDismiss: finishSessionAction) { sessionActionsSheet }
        // The keyboard leaves little vertical room for session controls in
        // landscape. Keep those targets usable; forms retain the user's size.
        .dynamicTypeSize(model.ready ? min(dynamicTypeSize, .xxxLarge) : dynamicTypeSize)
        .statusBarHidden(model.ready)
        // The desktop canvas is always black; keep its navigation and controls
        // legible even when the rest of the app follows a light appearance.
        .preferredColorScheme(.dark)
    }

    private var effectiveTouchMode: TouchMode {
        sessionTouchMode ?? (model.isMobileHost ? .nativeTouch : touchMode)
    }

    private var touchModeBinding: Binding<TouchMode> {
        Binding(
            get: { effectiveTouchMode },
            set: { next in
                sessionTouchMode = next
                if !model.isMobileHost || next != .nativeTouch {
                    touchMode = next
                }
            }
        )
    }

    private func revealControls() {
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { controlsVisible = true }
        activity = UUID()
    }
    private func hideControls() {
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) { controlsVisible = false }
    }
    private var canHideControls: Bool {
        model.ready && !game.enabled && !keyboard && !actions && !actionsPresented && !scrollingShortcuts
            && !UIAccessibility.isVoiceOverRunning && !UIAccessibility.isSwitchControlRunning
    }
    private func shortcutScrollChanged(_ previous: ScrollPhase, _ current: ScrollPhase) {
        scrollingShortcuts = current != .idle
        revealControls()
    }
    private func finishSessionAction() {
        actionsPresented = false
        revealControls()
    }
    private var actionsButton: some View {
        Button { actions = true } label: {
            Image(systemName: "ellipsis").frame(width: 44, height: 44).contentShape(Rectangle())
        }
            .accessibilityLabel(L("Session actions", "会话操作"))
            .disabled(!model.ready).accessibilityIdentifier("sessionMenu")
    }
    private var gameControls: some View {
        ZStack(alignment: .topTrailing) {
            if game.showControls || game.route == .monitor {
                GamepadOverlay(input: model.gameInput, route: game.route, swapped: swapGamepad)
                    .opacity(gamepadOpacity)
                    .padding(.top, 50)
            }
            HStack(spacing: 8) {
                if game.mirror || game.route == .monitor {
                    ComputerGamepadStatus(input: model.gameInput)
                }
                Spacer(minLength: 0)
                gameToolbar.layoutPriority(1)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
    }

    private var gameToolbar: some View {
        HStack(spacing: 0) {
            if game.route != .monitor {
                Button { game.showControls.toggle() } label: {
                    Image(systemName: game.showControls ? "gamecontroller.fill" : "gamecontroller")
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel(game.showControls ? L("Hide controller", "隐藏屏幕手柄") : L("Show controller", "显示屏幕手柄"))
                .accessibilityIdentifier("toggleGamepad")
                keyboardButton
            }
            actionsButton
            Button { game = GameMode() } label: {
                Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(L("Exit game mode", "退出游戏模式"))
            .accessibilityIdentifier("exitGameMode")
        }.buttonStyle(.plain).modifier(SessionGlass())
    }
    private var sessionHeader: some View {
        HStack {
            Button { model.disconnect() } label: {
                Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
            }
                .accessibilityLabel(L("Disconnect", "断开连接"))
                .accessibilityIdentifier("disconnectButton")
            Spacer(minLength: 8)
            VStack(spacing: 2) {
                Text(model.sessionTitle).font(.headline).lineLimit(1).truncationMode(.middle)
                Text(model.status).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    .accessibilityIdentifier("sessionStatus")
            }
            Spacer(minLength: 8)
            Button(action: hideControls) {
                Image(systemName: "chevron.up").frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(L("Hide controls", "隐藏操作栏"))
            .accessibilityIdentifier("hideSessionControls")
            actionsButton
        }
        .padding(6).modifier(SessionGlass()).frame(maxWidth: 780)
        .accessibilityElement(children: .contain)
    }

    private var networkRecovery: some View {
        ScrollView {
            VStack(spacing: 16) {
                Image(systemName: model.networkOffline ? "wifi.slash" : "arrow.clockwise")
                    .font(.title).accessibilityHidden(true)
                Text(model.networkOffline ? L("Network disconnected", "网络已断开") : L("Reconnecting…", "正在重新连接…"))
                    .font(.headline)
                Text(model.networkOffline
                     ? L("The session will reconnect automatically when the network is available.", "网络恢复后将自动尝试重新连接。")
                     : L("Keep this screen open while we reconnect.", "请保持此页面打开，等待重新连接。"))
                    .font(.subheadline)
                Button(L("Disconnect", "断开连接")) { model.disconnect() }
                    .buttonStyle(.glass).controlSize(.large)
            }
            .multilineTextAlignment(.center)
            .padding(24).frame(maxWidth: 420).frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .defaultScrollAnchor(.center, for: .alignment)
        .dynamicTypeSize(dynamicTypeSize)
        .accessibilityIdentifier("networkDisconnectedOverlay")
    }

    static let functionKeys: [(title: String, code: Int)] = [
        ("F1", 122), ("F2", 120), ("F3", 99), ("F4", 118),
        ("F5", 96), ("F6", 97), ("F7", 98), ("F8", 100),
        ("F9", 101), ("F10", 109), ("F11", 103), ("F12", 111),
    ]

    private var functionKeyControls: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(Self.functionKeys, id: \.code) { item in
                    key(item.title, name: item.title, code: item.code)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .font(.callout.weight(.medium)).buttonStyle(.plain).foregroundStyle(.primary)
        .padding(6).modifier(SessionGlass())
        .frame(maxWidth: 780)
        .accessibilityIdentifier("remoteFunctionKeys")
        .accessibilityElement(children: .contain)
        .onScrollPhaseChange(shortcutScrollChanged)
    }

    private var controls: some View {
        HStack(spacing: 4) {
            if keyboard {
                actionsButton
                Divider().frame(height: 24)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    toggleButton("Fn", name: L("Function keys", "功能键 F1–F12"), selected: fnKeys, id: "remoteFnKeys") {
                        fnKeys.toggle()
                        revealControls()
                    }
                    modifier("⌘", name: L("Command", "Command 键"), bit: 16)
                    modifier("Ctrl", name: L("Control", "Control 键"), bit: 4)
                    modifier("⌥", name: L("Option", "Option 键"), bit: 8)
                    modifier("⇧", name: L("Shift", "Shift 键"), bit: 2)
                    key("Esc", name: L("Escape", "Escape 键"), code: 53)
                    key("Tab", name: L("Tab", "制表键"), code: 48)
                    key("↵", name: L("Return", "回车键"), code: 36)
                    key("←", name: L("Left arrow", "向左"), code: 123)
                    key("↑", name: L("Up arrow", "向上"), code: 126)
                    key("↓", name: L("Down arrow", "向下"), code: 125)
                    key("→", name: L("Right arrow", "向右"), code: 124)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("remoteKeys")
            .onScrollPhaseChange(shortcutScrollChanged)
            Divider().frame(height: 24)
            keyboardButton
        }
        .font(.callout.weight(.medium)).buttonStyle(.plain).foregroundStyle(.primary)
        .padding(6).modifier(SessionGlass())
        .frame(maxWidth: 780)
        .accessibilityElement(children: .contain)
    }
    private var keyboardButton: some View {
        Button {
            keyboardState = keyboard ? .dismissed : .manual
        } label: {
            Image(systemName: keyboard ? "keyboard.chevron.compact.down" : "keyboard")
                .frame(width: 48, height: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(L("Keyboard", "键盘"))
        .accessibilityValue(keyboard ? L("Shown", "已显示") : L("Hidden", "已隐藏"))
        .accessibilityIdentifier("remoteKeyboard")
        .disabled(!inputAllowed)
    }

    private func toggleButton(_ title: String, name: String, selected: Bool, id: String? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) { shortcutLabel(title) }
            .background(selected ? Color.accentColor.opacity(0.22) : .clear, in: RoundedRectangle(cornerRadius: 12))
            .overlay(alignment: .bottom) {
                if selected { Circle().fill(Color.accentColor).frame(width: 4, height: 4).padding(.bottom, 3) }
            }
            .accessibilityLabel(name).accessibilityValue(selected ? L("On", "已开启") : L("Off", "已关闭"))
            .accessibilityAddTraits(selected ? .isSelected : [])
            .accessibilityIdentifier(id ?? title)
    }
    private func modifier(_ title: String, name: String, bit: Int) -> some View {
        toggleButton(title, name: name, selected: modifiers & bit != 0) {
            modifiers ^= bit; revealControls()
        }
    }
    private func key(_ title: String, name: String, code: Int) -> some View {
        Button {
            // Tab and Shift-Tab intentionally select a new field, just like a tap.
            if code == 48 && modifiers & ~2 == 0 { keyboardState.selectedTarget() }
            model.key(code, modifiers: modifiers)
            revealControls()
        } label: { shortcutLabel(title) }
            .accessibilityLabel(name).accessibilityIdentifier(title)
    }
    private func shortcutLabel(_ title: String) -> some View {
        Text(title).padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
    }

    private var clipboardEditor: some View {
        Form {
            Section(L("Send to computer", "发送到电脑")) {
                TextEditor(text: $clipboardText).frame(minHeight: 140)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityLabel(L("Clipboard text", "剪贴板文本"))
                PasteButton(payloadType: String.self) { strings in clipboardText = strings.joined(separator: "\n") }
                Button(L("Send text", "发送文本")) {
                    if model.sendClipboard(clipboardText) {
                        clipboardText = ""
                        actions = false
                    }
                }
                .disabled(clipboardText.isEmpty)
            }
            Section {
                Button(L("Copy computer clipboard", "复制电脑剪贴板")) {
                    if model.copyRemoteClipboard() { actions = false }
                }
            }
            Section {
                if let url = URL(string: UIApplication.openSettingsURLString) {
                    Button {
                        UIApplication.shared.open(url)
                    } label: {
                        Label(L("Open system settings", "打开系统设置"), systemImage: "gearshape")
                    }
                }
            } footer: {
                Text(L(
                    "Text clipboard syncs automatically in both directions during the session. To avoid system paste prompts when switching apps, set Paste from Other Apps to Allow in Settings.",
                    "会话中已开启自动双向文本剪贴板同步。若切换应用时系统反复弹出粘贴确认，可在系统设置中将“从其他 App 粘贴”设为“允许”。"
                ))
            }
            if let error = model.error {
                Section { Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red) }
            }
        }
        .modifier(MobileContentWidth())
        .navigationTitle(L("Clipboard", "剪贴板")).navigationBarTitleDisplayMode(.inline)
        .onAppear { keyboardState.userDismissed() }
        .toolbar { doneAction }
    }

    @ToolbarContentBuilder private var doneAction: some ToolbarContent {
        ToolbarItem(placement: .confirmationAction) {
            Button(L("Done", "完成")) { actions = false }
        }
    }

    private var sessionActionsSheet: some View {
        NavigationStack {
            List {
                Section(L("Control", "操控")) {
                    TouchModePicker(
                        mode: touchModeBinding,
                        modes: model.isMobileHost ? TouchMode.allCases : TouchMode.desktopCases
                    )
                    NavigationLink {
                        TouchGestureGuide(mode: effectiveTouchMode)
                            .onAppear { keyboardState.userDismissed() }
                            .toolbar { doneAction }
                    } label: {
                        Label(L("Touch gestures", "触控手势"), systemImage: "hand.draw")
                    }
                    SessionKeyboardSettings(supported: model.textFocusSession != nil)
                }
                GameModeSettings(game: $game, swapped: $swapGamepad, opacity: $gamepadOpacity,
                                 native: model.supportsGamepad, monitor: model.supportsLocalGamepad)
                Section(L("Display", "画面")) {
                    Button { fitRequest += 1; actions = false } label: {
                        Label(L("Fit to screen", "适应屏幕"), systemImage: "arrow.down.right.and.arrow.up.left")
                    }
                    Button { stats.toggle(); actions = false } label: {
                        Label(stats ? L("Hide performance", "隐藏性能信息") : L("Performance", "性能信息"), systemImage: "gauge.with.dots.needle.50percent")
                    }
                    if model.canRefresh {
                        Button { model.refresh(); actions = false } label: {
                            Label(L("Refresh picture", "刷新画面"), systemImage: "arrow.clockwise")
                        }
                    }
                }
                if model.remoteAudio || model.remoteClipboard {
                    Section {
                        if model.remoteAudio {
                            Button { model.muted.toggle(); actions = false } label: {
                                Label(model.muted ? L("Unmute audio", "取消静音") : L("Mute audio", "静音"),
                                      systemImage: model.muted ? "speaker.wave.2" : "speaker.slash")
                            }
                        }
                        if model.remoteClipboard {
                            NavigationLink { clipboardEditor } label: {
                                Label(L("Clipboard", "剪贴板"), systemImage: "doc.on.clipboard")
                            }
                        }
                    }
                }
            }
            .accessibilityIdentifier("sessionActionsList")
            .modifier(MobileContentWidth())
            .navigationTitle(L("Session actions", "会话操作")).navigationBarTitleDisplayMode(.inline)
            .toolbar { doneAction }
        }
        .dynamicTypeSize(dynamicTypeSize)
    }
}

struct SessionGlass: ViewModifier {
    func body(content: Content) -> some View {
        content.foregroundStyle(.white)
            .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 24))
            .glassEffect(.regular.tint(.black.opacity(0.3)), in: RoundedRectangle(cornerRadius: 24))
    }
}
