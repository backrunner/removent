import SwiftUI

struct ConnectionForm: View {
    @ObservedObject var model: ControllerModel
    @State var draft: ConnectionDraft
    let initialIssue: ConnectionIssue?
    var onEditSaved: (String) -> Void
    var onConnect: (ConnectionDraft) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var failure: ConnectionIssue?
    @State private var duplicate: (bookmark: Bookmark, connecting: Bool)?
    @State private var connecting = false
    @State private var cancelling = false
    @State private var loadingCredentials = false
    @State private var originalCredentials: [NativeCredential] = []
    @State private var confirmKeychainChanges = false
    @State private var keyboardVisible = false
    @State private var nativeCredentialFocused = false
    @State private var portSelection: TextSelection?
    @FocusState private var focused: ConnectionField?
    @State private var pendingFocus: ConnectionField?
    private enum FormAnchor { case relayVerification }

    private var hasHost: Bool { !draft.trimmedHost.isEmpty }
    private var hasLoginFieldsToClear: Bool { !draft.password.isEmpty || !draft.nativeCredentials.isEmpty }
    private var formTitle: String {
        if typeSize.isAccessibilitySize { return L("Connection", "连接") }
        return draft.isTemporaryCorrection || draft.bookmarkID != nil ?
            L("Edit connection", "编辑连接") : L("Add connection", "添加连接")
    }
    private var editingField: Bool { focused != nil || nativeCredentialFocused || keyboardVisible }
    private var compactKeyboardBar: Bool { verticalSizeClass == .compact && editingField }
    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                ScrollViewReader { reader in
                    connectionFields
                        .onChange(of: draft.verifyRelayCertificate) {
                            guard draft.useRelay, !draft.verifyRelayCertificate else { return }
                            // The switch can be the last visible row above the Connect bar.
                            reader.scrollTo(FormAnchor.relayVerification, anchor: .center)
                        }
                        .onChange(of: pendingFocus) {
                            guard let field = pendingFocus else { return }
                            reader.scrollTo(field, anchor: .center)
                            if field == .password && !draft.replaceSavedPassword && draft.hasSavedPassword {
                                pendingFocus = nil
                            }
                        }
                        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
                            // The keyboard scrolls just the text input into view. Its error
                            // also needs space above the fixed Connect action.
                            if let field = focused, field == failure?.field || (field == .password && draft.replaceSavedPassword) {
                                reader.scrollTo(field, anchor: .center)
                            }
                        }
                }

                HStack(spacing: 10) {
                    Button { submit(connect: true) } label: {
                        Text(L("Connect", "连接"))
                            .lineLimit(1)
                            .minimumScaleFactor(0.85)
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(PrimaryActionStyle())
                    .controlSize(compactKeyboardBar ? .regular : .large)
                    .disabled(connecting || loadingCredentials || !hasHost)
                    .accessibilityIdentifier("connectButton")
                    if editingField {
                        Button(action: dismissKeyboard) {
                            Image(systemName: "keyboard.chevron.compact.down")
                                .font(.system(size: 20, weight: .medium))
                                .frame(minWidth: 32, minHeight: 32)
                        }
                        .buttonStyle(.glass)
                        .buttonBorderShape(.circle)
                        .controlSize(compactKeyboardBar ? .regular : .large)
                        .accessibilityLabel(L("Done", "完成"))
                        .accessibilityIdentifier("dismissKeyboard")
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, compactKeyboardBar ? 6 : 8)
                .padding(.bottom, compactKeyboardBar ? 6 : 10)
                .frame(maxWidth: .infinity)
                .background(
                    Color(uiColor: .systemGroupedBackground)
                        .ignoresSafeArea(edges: .bottom)
                )
            }
            .modifier(MobileContentWidth())
            .navigationTitle(formTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("Cancel", "取消"), systemImage: "xmark", action: cancel).labelStyle(.iconOnly)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("Save", "保存"), systemImage: "checkmark") { submit(connect: false) }
                        .labelStyle(.iconOnly).disabled(!hasHost || connecting || loadingCredentials || draft.isPairingCode)
                        .accessibilityIdentifier("saveConnectionButton")
                }
            }
            .alert(L("Check connection details", "请检查连接信息"), isPresented: Binding(
                get: { failure != nil && failure?.field == nil },
                set: { if !$0 { failure = nil } }
            )) { Button(L("OK", "好"), role: .cancel) {} } message: {
                Text(failure?.message ?? "")
            }
            .alert(L("Update Keychain?", "更新钥匙串？"), isPresented: $confirmKeychainChanges) {
                Button(L("Update and connect", "更新并连接")) { submit(connect: true, confirmed: true) }
                Button(L("Cancel", "取消"), role: .cancel) {}
            } message: {
                Text(L("The sign-in changes will stay on this device. The connection settings won’t be saved.",
                       "登录凭据的更改会保留在此设备上。本次连接设置不会保存。"))
            }
            .alert(L("Connection already saved", "此连接已保存"), isPresented: Binding(
                get: { duplicate != nil },
                set: { if !$0 { duplicate = nil } }
            ), presenting: duplicate) { match in
                Button(L("Edit saved connection", "编辑已有连接")) {
                    onEditSaved(match.bookmark.id)
                    dismiss()
                }
                if match.connecting {
                    Button(L("Connect once", "仅连接一次")) {
                        draft.rememberOnConnect = false
                        onConnect(draft)
                        dismiss()
                    }
                }
                Button(L("Cancel", "取消"), role: .cancel) {}
            } message: { match in
                Text(L("The settings and password for “\(match.bookmark.title)” are unchanged. Edit the saved connection to update them.",
                       "“\(match.bookmark.title)”的设置和密码已保留。如需更改，请编辑已有连接。"))
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
                keyboardVisible = true
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                keyboardVisible = false
            }
            .onAppear {
                if let initialIssue { showIssue(initialIssue) }
            }
            .task(id: cancelling) {
                if cancelling { dismiss() }
            }
            .onChange(of: draft.protocol) { _, proto in
                failure = nil
                draft.port = String(proto.port); draft.useRelay = false; draft.password = ""
                draft.username = ""; draft.domain = ""; draft.allowUntrustedCertificate = false
            }
            .onChange(of: draft.useRelay) { _, _ in
                failure = nil
                draft.password = ""
                draft.replaceSavedPassword = false
            }
            .onChange(of: draft.host) { _, _ in
                draft.hostFingerprint = ""
                clearIssue(.host)
                if !draft.showsPort { clearIssue(.port) }
            }
            .onChange(of: draft.relayEndpoint) { _, _ in
                clearIssue(.relayEndpoint)
                draft.relayFingerprint = ""; draft.hostFingerprint = ""
            }
            .onChange(of: draft.relayTransport) { _, _ in draft.relayFingerprint = "" }
            .onChange(of: draft.relayServerName) { _, _ in clearIssue(.relayServerName); draft.relayFingerprint = "" }
            .onChange(of: draft.replaceSavedPassword) { _, replacing in
                clearIssue(.password)
                draft.password = ""
                if replacing { pendingFocus = .password }
            }
            .task(id: draft.nativeCredentialScope) {
                originalCredentials = []
                draft.nativeCredentials = []; draft.nativeCredentialRequest = nil
                guard draft.canEditNativeCredentials else {
                    loadingCredentials = false; return
                }
                loadingCredentials = true
                let snapshot = draft
                do {
                    let credentials = try await model.loadNativeCredentials(snapshot)
                    guard !Task.isCancelled, draft.nativeCredentialScope == snapshot.nativeCredentialScope else { return }
                    originalCredentials = credentials
                    draft.nativeCredentials = credentials
                    draft.nativeCredentialRequest = try snapshot.request(audio:false, clipboard:false)
                } catch {
                    guard !Task.isCancelled else { return }
                    failure = ConnectionIssue.from(error, draft: draft)
                }
                loadingCredentials = false
            }
            .disabled(connecting)
        }
        .interactiveDismissDisabled(connecting)
        .background {
            LoginSheetDismissal {
                if !connecting && !cancelling && hasLoginFieldsToClear { clearLoginFields() }
            }
            .allowsHitTesting(false).accessibilityHidden(true)
        }
    }

    private var connectionFields: some View {
        Form {
            Section {
                if typeSize.isAccessibilitySize {
                    protocolPicker.pickerStyle(.menu)
                } else {
                    protocolPicker.pickerStyle(.segmented)
                }
                connectionField(draft.useRelay ? L("Room or connection code", "房间或连接码") : (draft.protocol == .removent ? L("Address or connection code", "地址或连接码") : L("Address", "地址")), field: .host) {
                    TextField(addressPlaceholder, text: $draft.host)
                        .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                        .accessibilityIdentifier("connectionHost")
                }
                if draft.showsPort {
                    connectionField(L("Port", "端口"), field: .port) {
                        TextField(L("Port", "端口"), text: $draft.port, selection: $portSelection)
                            .keyboardType(.numberPad)
                            .onChange(of: focused) {
                                if focused == .port {
                                    portSelection = TextSelection(range: draft.port.startIndex..<draft.port.endIndex)
                                }
                            }
                            .onChange(of: draft.port) { clearIssue(.port) }
                            .accessibilityIdentifier("connectionPort")
                    }
                }
                connectionField(L("Name", "名称"), field: .name) {
                    TextField(L("Optional", "选填"), text: $draft.name)
                        .onChange(of: draft.name) { clearIssue(.name) }
                        .accessibilityIdentifier("connectionName")
                }
            } header: { sectionHeading(L("Computer", "电脑")) }
            if draft.protocol == .removent {
                Section {
                    Picker(L("Quality ceiling", "画质上限"), selection: $draft.videoQuality) {
                        ForEach(VideoQuality.allCases) { quality in
                            Text(quality.title).tag(quality)
                        }
                    }.accessibilityIdentifier("videoQuality")
                    Toggle(isOn: $draft.useRelay) {
                        Text(L("Connect through relay", "通过中继连接")).fixedSize(horizontal: false, vertical: true)
                    }
                    .accessibilityIdentifier("useRelay")
                    if draft.useRelay {
                        connectionField(L("Relay address", "中继地址"), field: .relayEndpoint) {
                            TextField("removent://relay.example:443", text: $draft.relayEndpoint)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                                .accessibilityIdentifier("relayEndpoint")
                        }
                        Picker(L("Transport", "传输方式"), selection: $draft.relayTransport) {
                            Text("Cloudflare / HTTPS").tag("websocket")
                            Text("VPS / QUIC").tag("quic")
                        }.accessibilityIdentifier("relayTransport")
                        connectionField(L("SNI (optional)", "SNI（选填）"), field: .relayServerName) {
                            TextField(L("Default: relay hostname", "默认使用中继域名"), text: $draft.relayServerName)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                                .accessibilityIdentifier("relayServerName")
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            Toggle(L("Verify relay certificate", "验证中继证书"), isOn: $draft.verifyRelayCertificate)
                                .accessibilityIdentifier("verifyRelayCertificate")
                            if !draft.verifyRelayCertificate {
                                Label {
                                    Text(L("The connection is encrypted, but the relay's identity is not verified.", "连接仍然加密，但不验证中继的身份。"))
                                        .fixedSize(horizontal: false, vertical: true)
                                        .accessibilityIdentifier("relayVerificationWarning")
                                } icon: {
                                    Image(systemName: "exclamationmark.shield").accessibilityHidden(true)
                                }
                                .font(.footnote).foregroundStyle(.primary)
                            }
                        }
                        .id(FormAnchor.relayVerification)
                    }
                }
            }
            if draft.acceptsPassword {
                Section {
                    if draft.requiresCredentialReview {
                        Text(L("Passwords don’t sync with iCloud. Check the account and enter a password on this device if needed.",
                               "密码不会通过 iCloud 同步。请确认账号，如需密码，请在此设备上输入。"))
                            .font(.subheadline).fixedSize(horizontal: false, vertical: true)
                    }
                    if draft.protocol != .removent {
                        connectionField(L("Username", "用户名"), field: .username) {
                            TextField(draft.protocol == .vnc ? L("Optional for VNC", "VNC 可选填") : L("Username", "用户名"), text: $draft.username)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().textContentType(.username)
                                .onChange(of: draft.username) { clearIssue(.username) }
                                .accessibilityIdentifier("connectionUsername")
                        }
                    }
                    if draft.hasSavedPassword {
                        Toggle(L("Change saved password", "修改已保存的密码"), isOn: $draft.replaceSavedPassword)
                            .accessibilityIdentifier("replaceSavedPassword")
                        if !draft.replaceSavedPassword, failure?.field == .password {
                            errorLabel.id(ConnectionField.password)
                        }
                    }
                    if !draft.hasSavedPassword || draft.replaceSavedPassword {
                        connectionField(draft.useRelay ? L("Relay access password", "中继访问密码") : L("Password", "密码"), field: .password) {
                            SecureField(draft.useRelay ? L("Optional", "选填") : L("Password", "密码"), text: $draft.password)
                                .textContentType(.password).accessibilityIdentifier("connectionPassword")
                        }
                    }
                    if draft.protocol == .rdp {
                        connectionField(L("Domain", "域"), field: .domain) {
                            TextField(L("Optional", "选填"), text: $draft.domain)
                                .textInputAutocapitalization(.never).autocorrectionDisabled()
                                .accessibilityIdentifier("connectionDomain")
                        }
                        Toggle(L("Allow untrusted certificate", "允许不受信任的证书"), isOn: $draft.allowUntrustedCertificate)
                            .accessibilityIdentifier("allowUntrustedCertificate")
                    }
                } header: { sectionHeading(L("Authentication", "身份验证")) } footer: {
                    if !draft.replaceSavedPassword && failure?.field != .password {
                        Text(authenticationHint).font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                    }
                }
            }
            NativeCredentialFields(credentials: $draft.nativeCredentials) {
                nativeCredentialFocused = $0
            }
            Section {
                Toggle(isOn: $draft.rememberOnConnect) {
                    Text(draft.isPairingCode ? L("Remember this computer", "记住此电脑") :
                        draft.bookmarkID == nil ? L("Save on connect", "连接时保存") : L("Save changes on connect", "连接时保存更改"))
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("saveConnection")
            } footer: {
                if draft.isPairingCode && draft.rememberOnConnect {
                    Text(L("Only the computer address is saved after pairing. The temporary code isn’t saved.",
                           "配对成功后会记住这台电脑的地址，临时连接码不会保存。"))
                        .foregroundStyle(Color(.mobileSecondaryText))
                }
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .listSectionSpacing(18)
    }

    private var addressPlaceholder: String {
        guard draft.protocol == .removent && !typeSize.isAccessibilitySize else { return draft.useRelay ? "studio" : "mac.local" }
        return draft.useRelay ? L("Room or 12-digit code", "房间名或 12 位连接码") : L("mac.local or 12-digit code", "mac.local 或 12 位连接码")
    }

    private var authenticationHint: String {
        if draft.hasSavedPassword {
            return L("The saved password is kept for this computer and account.", "将保留此电脑和账号已保存的密码。")
        }
        return draft.useRelay
            ? L("Provided by the relay administrator, if required.", "仅在中继要求时填写，由管理员提供。")
            : L("Saved credentials are stored in Keychain.", "保存的凭据存放在系统钥匙串中。")
    }

    @ViewBuilder private var errorLabel: some View {
        if let failure {
            Label {
                Text(failure.message).fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("connectionError")
            } icon: {
                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.red)
            }
            .font(.footnote).foregroundStyle(.primary)
        }
    }

    private func clearIssue(_ field: ConnectionField) {
        if failure?.field == field { failure = nil }
    }

    private func connectionField<Content: View>(_ title: String, field: ConnectionField, @ViewBuilder content: () -> Content) -> some View {
        let inline = (field == .port || field == .name) && !typeSize.isAccessibilitySize
        let layout = inline ? AnyLayout(HStackLayout(spacing: 12)) : AnyLayout(VStackLayout(alignment: .leading, spacing: 6))
        let next = draft.nextField(after: field)
        return VStack(alignment: .leading, spacing: 6) {
            layout {
                Text(title).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                    .fixedSize(horizontal: inline, vertical: true).accessibilityHidden(true)
                content().focused($focused, equals: field).accessibilityLabel(title)
                    .multilineTextAlignment(inline ? .trailing : .leading)
                    .submitLabel(next == nil ? .done : .next)
                    .onSubmit {
                        if let next { pendingFocus = next }
                        else { dismissKeyboard() }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if failure?.field == field { errorLabel }
            if field == .password && draft.replaceSavedPassword {
                Text(L("Enter a new password. Saving with this field empty removes the saved password.",
                       "请输入新密码。留空并保存会移除此连接已保存的密码。"))
                    .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("passwordReplacementHint")
            }
        }
        .padding(.vertical, inline ? 0 : 4)
        .contentShape(Rectangle())
        .simultaneousGesture(TapGesture().onEnded { focused = field })
        .id(field)
        .task(id: pendingFocus) {
            // Form builds offscreen rows lazily. Give focus to the destination
            // once its field is mounted, including after scrolling to an error.
            guard pendingFocus == field else { return }
            await Task.yield()
            guard !Task.isCancelled, pendingFocus == field else { return }
            focused = field
            pendingFocus = nil
        }
    }

    private var protocolPicker: some View {
        Picker(L("Protocol", "协议"), selection: $draft.protocol) {
            ForEach(ConnectionProtocol.allCases) { Text($0.title).tag($0) }
        }.disabled(draft.bookmarkID != nil)
    }
    private func dismissKeyboard() {
        pendingFocus = nil
        focused = nil
        nativeCredentialFocused = false
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }

    private func cancel() {
        guard !connecting else { return }
        guard hasLoginFieldsToClear else { dismiss(); return }
        // Removing filled login fields can trigger a system Save Password prompt.
        // Let AutoFill see the empty fields before closing the cancelled sheet.
        dismissKeyboard()
        clearLoginFields()
        cancelling = true
    }

    private func clearLoginFields() {
        draft.username = ""
        draft.password = ""
        for index in draft.nativeCredentials.indices { draft.nativeCredentials[index].value = "" }
    }

    private func submit(connect: Bool, confirmed: Bool = false) {
        guard !connecting, !loadingCredentials, hasHost else { return }
        do { try model.validate(draft) }
        catch { showIssue(error); return }
        let changes = draft.nativeCredentials.filter { !originalCredentials.contains($0) }
        if connect && !draft.rememberOnConnect && !changes.isEmpty && !confirmed {
            confirmKeychainChanges = true
            return
        }
        connecting = true
        dismissKeyboard()
        Task { @MainActor in
            do {
                var submitted = draft
                let saveDetails = !connect || (draft.rememberOnConnect && !draft.isPairingCode)
                // Resolve a possible duplicate before applying any Keychain edits.
                if saveDetails && draft.bookmarkID == nil {
                    submitted.bookmarkID = try model.save(draft)
                }
                try await model.saveNativeCredentials(draft, changes: changes)
                originalCredentials = draft.nativeCredentials
                if saveDetails && draft.bookmarkID != nil {
                    submitted.bookmarkID = try model.save(draft)
                }
                submitted.nativeCredentials = []
                submitted.nativeCredentialRequest = nil
                if connect { onConnect(submitted) }
                dismiss()
            } catch let existing as ExistingConnection {
                connecting = false
                duplicate = (existing.bookmark, connect)
            } catch { connecting = false; showIssue(error) }
        }
    }

    private func showIssue(_ error: Error) {
        let issue = ConnectionIssue.from(error, draft: draft)
        failure = issue
        guard let field = issue.field else { return }
        pendingFocus = field
        AccessibilityNotification.Announcement(issue.message).post()
    }
}
