import SwiftUI

struct SessionView: View {
    @ObservedObject var model: ControllerModel
    @AppStorage("touchMode") private var touchMode = TouchMode.direct
    @State private var sessionTouchMode: TouchMode?
    @State private var fitRequest = 0
    @State private var keyboard = false
    @State private var fnKeys = false
    @State private var stats = false
    @State private var pin = ""
    @State private var systemUsername = ""
    @State private var rememberCredentials = false
    @State private var certificateAlertPresented = false
    @State private var certificateAlert: CertificatePrompt?
    @State private var modifiers = 0
    @State private var clipboard = false
    @State private var clipboardText = ""
    @State private var gestures = false
    @State private var actions = false
    @State private var actionsPresented = false
    private enum PendingSheet { case clipboard, gestures }
    @State private var pendingSheet: PendingSheet?
    @State private var controlsVisible = true
    @State private var scrollingShortcuts = false
    @State private var activity = UUID()
    @State private var shortcutsHeight: CGFloat = 0
    @State private var keyboardFrame = CGRect.zero
    @State private var windowSize = CGSize.zero
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @FocusState private var pinFocused: Bool
    @FocusState private var systemUsernameFocused: Bool

    var body: some View {
        NavigationStack {
            GeometryReader { safeGeometry in
                GeometryReader { geometry in
                    // The actual window stays full-sized when UIKit changes its
                    // keyboard/home-indicator insets, but follows real rotation
                    // and iPad window resizing, including hardware keyboard use.
                    let viewport = Self.viewportSize(available: geometry.size, window: windowSize, ready: model.ready)
                    let frame = CGRect(origin: .zero, size: viewport)
                    let overlap = keyboard && model.ready ? frame.intersection(keyboardFrame) : .null
                    let basePadding = safeGeometry.safeAreaInsets.bottom + 8
                    let coversShortcuts = !overlap.isEmpty && overlap.maxY > frame.maxY - basePadding - shortcutsHeight
                    let bottomPadding = coversShortcuts ? max(basePadding, frame.maxY - overlap.minY + 8) : basePadding
                    let visible = CGRect(x: frame.minX + safeGeometry.safeAreaInsets.leading,
                                         y: frame.minY + safeGeometry.safeAreaInsets.top,
                                         width: max(1, frame.width - safeGeometry.safeAreaInsets.leading - safeGeometry.safeAreaInsets.trailing),
                                         height: max(1, frame.height - safeGeometry.safeAreaInsets.top - bottomPadding - shortcutsHeight - 4))
                    let typingViewport = overlap.isEmpty ? nil : Self.uncoveredArea(in: visible, avoiding: overlap)

                    ZStack(alignment: .topLeading) {
                        RemoteCanvas(model: model, keyboard: $keyboard, modifiers: $modifiers,
                                     touchMode: effectiveTouchMode, fitRequest: fitRequest, typingViewport: typingViewport,
                                     inputAllowed: scenePhase == .active && !model.recovering && !model.networkOverlay
                                         && !actions && !actionsPresented && !clipboard && !gestures && pendingSheet == nil,
                                     onWindowSizeChange: { windowSize = $0 },
                                     onKeyboardFrameChange: { keyboardFrame = $0 })
                            .frame(width: viewport.width, height: viewport.height)
                            .accessibilityIdentifier("remoteCanvas")
                            .accessibilityLabel(L("Remote desktop", "远程桌面"))
                            .accessibilityValue("\(model.receivedFrames)")
                        if !model.ready && !model.networkOverlay { connectionState }
                        if model.ready && (stats || model.error != nil) {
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
                        if model.ready {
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
                            .opacity(controlsVisible ? 1 : 0)
                            .allowsHitTesting(controlsVisible && !model.networkOverlay)
                            .accessibilityHidden(!controlsVisible || model.networkOverlay)
                            if !controlsVisible && !model.networkOverlay {
                                Button(action: revealControls) {
                                    Image(systemName: "ellipsis").frame(width: 44, height: 44).contentShape(Rectangle())
                                }
                                    .modifier(SessionGlass())
                                    .padding(.top, safeGeometry.safeAreaInsets.top + 8)
                                    .padding(.trailing, max(12, safeGeometry.safeAreaInsets.trailing))
                                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                                    .accessibilityLabel(L("Show controls", "显示操作栏"))
                                    .accessibilityIdentifier("showSessionControls")
                            }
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
                            ZStack {
                                Color.black.opacity(0.75)
                                VStack(spacing: 16) {
                                    Image(systemName: model.networkOffline ? "wifi.slash" : "arrow.clockwise").font(.title)
                                    Text(model.networkOffline ? L("Network disconnected", "网络已断开") : L("Reconnecting…", "正在重新连接…")).font(.headline)
                                    Text(L("The session will reconnect automatically when the network is available.", "网络恢复后将自动尝试重新连接。")).font(.subheadline).multilineTextAlignment(.center)
                                    Button(L("Disconnect", "断开连接")) { model.disconnect() }
                                }.padding(24).frame(maxWidth: 380)
                            }.frame(maxWidth: .infinity, maxHeight: .infinity)
                                .accessibilityIdentifier("networkDisconnectedOverlay")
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
                ToolbarItem(placement: .topBarLeading) {
                    Button { model.disconnect() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel(L("Disconnect", "断开连接"))
                        .accessibilityIdentifier("disconnectButton")
                }
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 2) {
                        Text(model.sessionTitle).font(.headline).lineLimit(1)
                        Text(model.status).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            .accessibilityIdentifier("sessionStatus")
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    actionsButton
                }
            }
        }
        .ignoresSafeArea(.keyboard, edges: model.ready ? .all : [])
        .onChange(of: model.ready) { _, ready in
            if !ready {
                scrollingShortcuts = false
                sessionTouchMode = nil
                keyboard = false; fnKeys = false; modifiers = 0; keyboardFrame = .zero
                clipboard = false; gestures = false; actions = false; actionsPresented = false
                pendingSheet = nil
            }
            revealControls()
        }
        .onChange(of: model.recovering) { _, recovering in
            if recovering {
                keyboard = false; fnKeys = false; modifiers = 0; keyboardFrame = .zero
                clipboard = false; gestures = false; actions = false; actionsPresented = false; pendingSheet = nil
            }
        }
        .onChange(of: keyboard) { _, _ in scrollingShortcuts = false; revealControls() }
        .onChange(of: fnKeys) { _, _ in scrollingShortcuts = false; revealControls() }
        .onChange(of: actions) { _, value in
            if value { actionsPresented = true }
            revealControls()
        }
        .onChange(of: clipboard) { _, _ in revealControls() }
        .onChange(of: gestures) { _, _ in revealControls() }
        .onReceive(NotificationCenter.default.publisher(for: UIAccessibility.voiceOverStatusDidChangeNotification)) { _ in revealControls() }
        .onReceive(NotificationCenter.default.publisher(for: UIAccessibility.switchControlStatusDidChangeNotification)) { _ in revealControls() }
        .task(id: activity) {
            guard canHideControls else { return }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            guard !Task.isCancelled, canHideControls else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.3)) { controlsVisible = false }
        }
        // Focus the rendered native field so system OTP providers can offer a code.
        .task(id: "\(model.needsPIN)-\(model.authenticationMode)") {
            pin = ""
            systemUsername = ""
            rememberCredentials = false
            pinFocused = model.needsPIN && model.authenticationMode != "system_account"
            systemUsernameFocused = model.needsPIN && model.authenticationMode == "system_account"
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
        .sheet(isPresented: $clipboard) { clipboardSheet }
        .sheet(isPresented: $gestures) { gestureSheet }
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
    private var canHideControls: Bool {
        model.ready && !keyboard && !actions && !actionsPresented && !clipboard && !gestures && !scrollingShortcuts
            && !UIAccessibility.isVoiceOverRunning && !UIAccessibility.isSwitchControlRunning
    }
    private func shortcutScrollChanged(_ previous: ScrollPhase, _ current: ScrollPhase) {
        scrollingShortcuts = current != .idle
        revealControls()
    }
    private func finishSessionAction() {
        actionsPresented = false
        let destination = pendingSheet
        pendingSheet = nil
        revealControls()
        guard model.ready else { return }
        switch destination {
        case .clipboard: clipboard = true
        case .gestures: gestures = true
        case nil: break
        }
    }
    private var actionsButton: some View {
        Button { actions = true } label: {
            Image(systemName: "ellipsis").frame(width: 44, height: 44).contentShape(Rectangle())
        }
            .accessibilityLabel(L("Session actions", "会话操作"))
            .disabled(!model.ready).accessibilityIdentifier("sessionMenu")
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
                Text(model.sessionTitle).font(.headline).lineLimit(1)
                Text(model.status).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    .accessibilityIdentifier("sessionStatus")
            }
            Spacer(minLength: 8)
            actionsButton
        }
        .padding(6).modifier(SessionGlass()).frame(maxWidth: 780)
        .accessibilityElement(children: .contain)
    }

    private var connectionState: some View {
        GeometryReader { geometry in
            ScrollView {
                VStack(spacing: 16) {
                    if model.needsPIN {
                        Image(systemName: "lock.shield").font(.system(size: 32)).foregroundStyle(.tint)
                            .accessibilityHidden(true)
                        Text(model.authenticationMode == "system_account" ? L("System account", "系统账户") : model.authenticationMode == "password" ? L("Access password", "访问口令") : model.authenticationMode == "otp" ? L("OTP verification", "OTP 验证") : L("Pair with computer", "与电脑配对")).font(.title3.bold())
                        Text(model.status).foregroundStyle(.secondary).multilineTextAlignment(.center)
                        if model.authenticationMode == "system_account" {
                            TextField(L("System username", "系统用户名"), text: $systemUsername)
                                .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                                .focused($systemUsernameFocused).submitLabel(.next)
                                .onSubmit { systemUsernameFocused = false; pinFocused = true }
                                .padding(12).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12))
                                .accessibilityIdentifier("authenticationUsername")
                            SecureField(L("Login password", "登录密码"), text: $pin)
                                .textContentType(.password).focused($pinFocused)
                                .submitLabel(.go).onSubmit(submitAuthentication)
                                .padding(12).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12))
                                .accessibilityIdentifier("authenticationSystemPassword")
                        } else if model.authenticationMode == "password" {
                            SecureField(L("Access password", "访问口令"), text: $pin)
                                .textContentType(.password).focused($pinFocused)
                                .submitLabel(.go).onSubmit(submitAuthentication)
                                .padding(12).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12))
                                .accessibilityIdentifier("authenticationPassword")
                        } else {
                        TextField(model.authenticationMode == "otp" ? L("Six-digit OTP", "六位动态验证码") : L("Six-digit PIN", "六位配对码"), text: $pin)
                            .font(.title2.monospacedDigit()).multilineTextAlignment(.center)
                            .keyboardType(.numberPad)
                            .textContentType(model.authenticationMode == "otp" ? .oneTimeCode : nil)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                            .focused($pinFocused)
                            .padding(12).background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12))
                            .accessibilityIdentifier(model.authenticationMode == "otp" ? "authenticationOTP" : "pairingPIN")
                            .onChange(of: pin) { _, value in
                                pin = String(value.filter { $0.isASCII && $0.isNumber }.prefix(6))
                            }
                        }
                        if model.authenticationMode == "otp" {
                            Text(L("Use a code suggested above the keyboard, or choose AutoFill in the text field menu to fill from 1Password or another authenticator.", "可使用键盘上方建议的验证码，或在输入框的“自动填充”菜单中选择 1Password 等验证器。"))
                                .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
                                .accessibilityIdentifier("otpAutofillHint")
                        }
                        if model.authenticationMode == "system_account" || model.authenticationMode == "password" {
                            Toggle(L("Remember credentials in Keychain", "记住凭据并存入钥匙串"), isOn: $rememberCredentials)
                                .accessibilityIdentifier("rememberNativeCredentials")
                        }
                        Button(action: submitAuthentication) {
                            Text(L("Connect", "连接")).frame(maxWidth: .infinity)
                        }
                        .buttonStyle(PrimaryActionStyle()).controlSize(.large).disabled(!canSubmitAuthentication)
                        .accessibilityIdentifier("pairingConnect")
                    } else if model.certificateDestination != nil {
                        Image(systemName: "checkmark.shield").font(.system(size: 32)).foregroundStyle(.tint)
                        Text(model.status).font(.headline).multilineTextAlignment(.center)
                    } else if model.isConnecting {
                        ProgressView().controlSize(.large)
                        Text(model.status).font(.headline).multilineTextAlignment(.center)
                    } else {
                        Image(systemName: "network.slash").font(.system(size: 32)).foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                        Text(model.status).font(.title3.bold()).multilineTextAlignment(.center)
                        Button { model.retry() } label: {
                            Label(L("Reconnect", "重新连接"), systemImage: "arrow.clockwise")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(PrimaryActionStyle()).controlSize(.large)
                    }
                    if let error = model.error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .font(.footnote).foregroundStyle(.red).textSelection(.enabled)
                    }
                }
                .frame(maxWidth: 420).padding(24)
                .frame(maxWidth: .infinity, minHeight: geometry.size.height.isFinite ? max(0, geometry.size.height) : 0)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(Color(uiColor: .systemGroupedBackground))
        }
    }

    private var canSubmitAuthentication: Bool {
        let hasPassword = !pin.isEmpty && pin.utf8.count <= 1024
        switch model.authenticationMode {
        case "system_account":
            return hasPassword && !systemUsername.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && systemUsername.utf8.count <= 256
        case "password": return hasPassword
        default: return pin.count == 6
        }
    }

    private func submitAuthentication() {
        guard model.needsPIN, canSubmitAuthentication else { return }
        pinFocused = false
        systemUsernameFocused = false
        if model.authenticationMode == "system_account" {
            model.submitSystemAccount(username: systemUsername, password: pin, remember: rememberCredentials)
        } else {
            model.submitPIN(pin, remember: rememberCredentials)
        }
        pin = ""; systemUsername = ""; rememberCredentials = false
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
            Button { keyboard.toggle() } label: {
                Image(systemName: keyboard ? "keyboard.chevron.compact.down" : "keyboard")
                    .frame(width: 48, height: 44).contentShape(Rectangle())
            }
                .accessibilityLabel(L("Keyboard", "键盘"))
                .accessibilityValue(keyboard ? L("Shown", "已显示") : L("Hidden", "已隐藏"))
                .accessibilityIdentifier("remoteKeyboard")
        }
        .font(.callout.weight(.medium)).buttonStyle(.plain).foregroundStyle(.primary)
        .padding(6).modifier(SessionGlass())
        .frame(maxWidth: 780)
        .accessibilityElement(children: .contain)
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
        Button { model.key(code, modifiers: modifiers); revealControls() } label: { shortcutLabel(title) }
            .accessibilityLabel(name).accessibilityIdentifier(title)
    }
    private func shortcutLabel(_ title: String) -> some View {
        Text(title).padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
    }

    private var clipboardSheet: some View {
        NavigationStack {
            Form {
                Section(L("Send to computer", "发送到电脑")) {
                    TextEditor(text: $clipboardText).frame(minHeight: 140)
                        .accessibilityLabel(L("Clipboard text", "剪贴板文本"))
                    PasteButton(payloadType: String.self) { strings in clipboardText = strings.joined(separator: "\n") }
                    Button(L("Send text", "发送文本")) {
                        if model.sendClipboard(clipboardText) { clipboard = false }
                    }
                    .disabled(clipboardText.isEmpty)
                }
                Section {
                    Button(L("Copy computer clipboard", "复制电脑剪贴板")) {
                        if model.copyRemoteClipboard() { clipboard = false }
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
            .modifier(SessionContentWidth())
            .navigationTitle(L("Clipboard", "剪贴板")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L("Done", "完成")) { clipboard = false } } }
        }
        .dynamicTypeSize(dynamicTypeSize)
    }
    private var sessionActionsSheet: some View {
        NavigationStack {
            List {
                Section(L("Control", "操控")) {
                    TouchModePicker(
                        mode: touchModeBinding,
                        modes: model.isMobileHost ? TouchMode.allCases : TouchMode.desktopCases
                    )
                    Button { keyboard = false; pendingSheet = .gestures; actions = false } label: {
                        Label(L("Touch gestures", "触控手势"), systemImage: "hand.draw")
                    }
                }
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
                            Button { keyboard = false; pendingSheet = .clipboard; actions = false } label: {
                                Label(L("Clipboard", "剪贴板"), systemImage: "doc.on.clipboard")
                            }
                        }
                    }
                }
            }
            .accessibilityIdentifier("sessionActionsList")
            .modifier(SessionContentWidth())
            .navigationTitle(L("Session actions", "会话操作")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L("Done", "完成")) { actions = false } } }
        }
        .dynamicTypeSize(dynamicTypeSize)
    }
    private var gestureSheet: some View {
        NavigationStack {
            List {
                if effectiveTouchMode == .nativeTouch {
                    Text(L("Tap, swipe or pinch on the remote screen just as you would on the device itself.",
                           "在远端屏幕上轻点、滑动或双指捏合，操作方式与直接使用该设备相同。"))
                } else {
                    desktopGestureGuide
                }
            }
            .modifier(SessionContentWidth())
            .navigationTitle(L("Touch gestures", "触控手势")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L("Done", "完成")) { gestures = false } } }
        }
        .dynamicTypeSize(dynamicTypeSize)
    }

    @ViewBuilder private var desktopGestureGuide: some View {
        if effectiveTouchMode == .trackpad {
            LabeledContent(L("Move pointer", "移动指针"), value: L("Slide one finger", "单指滑动"))
        }
        LabeledContent(L("Click", "单击"), value: L("Tap", "轻点"))
        LabeledContent(L("Right-click", "右键"), value: L("Two-finger tap", "双指轻点"))
        LabeledContent(
            L("Drag", "拖动"),
            value: effectiveTouchMode == .trackpad
                ? L("Touch and hold, or tap twice and drag", "长按后移动，或轻点两次按住拖动")
                : L("Touch and hold, then move", "长按后移动")
        )
        LabeledContent(L("Scroll computer", "滚动电脑页面"), value: L("Two-finger swipe", "双指滑动"))
        LabeledContent(L("Zoom", "缩放"), value: L("Pinch", "双指捏合"))
        LabeledContent(L("Pan zoomed picture", "平移放大画面"), value: effectiveTouchMode == .direct ? L("One-finger swipe", "单指滑动") : L("Three-finger swipe", "三指滑动"))
    }
}

struct SessionGlass: ViewModifier {
    func body(content: Content) -> some View {
        content.foregroundStyle(.white)
            .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 24))
            .glassEffect(.regular.tint(.black.opacity(0.3)), in: RoundedRectangle(cornerRadius: 24))
    }
}

private struct SessionContentWidth: ViewModifier {
    func body(content: Content) -> some View {
        content.frame(maxWidth: 720).frame(maxWidth: .infinity)
            .background(Color(uiColor: .systemGroupedBackground))
    }
}
