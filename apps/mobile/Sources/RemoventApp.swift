import SwiftUI

@main
struct RemoventApp: App {
    @UIApplicationDelegateAdaptor(MobileAppDelegate.self) private var delegate
    @StateObject private var model = ControllerModel()
    @Environment(\.scenePhase) private var phase
    var body: some Scene {
        WindowGroup {
            HomeView(model:model, discovery:model.discovery)
                .onAppear { delegate.sync = model.cloudSync }
                .onChange(of: phase) { _, phase in
                    model.handleScenePhase(phase)
                }
        }
    }
}

struct HomeView: View {
    @ObservedObject var model: ControllerModel
    @ObservedObject var discovery: BonjourDiscovery
    @State private var draft: ConnectionDraft?
    @State private var settings = false
    @State private var pendingConnection: ConnectionDraft?
    var nearby: [NearbyDevice] {
        NearbyDevice.visible(discovery.devices, excluding: model.bookmarks)
    }
    var body: some View {
        NavigationStack {
            List {
                if let error = model.error, !model.presentingSession {
                    Section {
                        Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red).textSelection(.enabled)
                        Button(L("Dismiss", "关闭提示")) { model.error = nil }
                    }
                }
                if model.bookmarks.isEmpty {
                    Section {
                        welcome
                            .listRowInsets(EdgeInsets(top: 20, leading: 20, bottom: 20, trailing: 20))
                            .listRowSeparator(.hidden)
                    }
                }
                if !model.bookmarks.isEmpty {
                    Section {
                        ForEach(model.bookmarks) { bookmark in
                            Button {
                                if bookmark.credentials_review_required { draft = ConnectionDraft(bookmark) }
                                else { model.connect(bookmark) }
                            } label: {
                                ComputerRow(name:bookmark.title, detail:bookmark.relay == nil ? displayAddress(bookmark.host, port: bookmark.port) : bookmark.host, protocolName:bookmark.protocol.title)
                            }
                            .accessibilityIdentifier("savedConnection-\(bookmark.id)")
                            .buttonStyle(.plain)
                            .accessibilityHint(bookmark.credentials_review_required ? L("Review connection details", "检查连接信息") : L("Connect to this computer", "连接到此电脑"))
                            .contextMenu {
                                Button(L("Edit", "编辑"), systemImage:"pencil") { draft = ConnectionDraft(bookmark) }
                                Button(L("Delete", "删除"), systemImage:"trash", role:.destructive) { model.delete(bookmark) }
                            }
                            .swipeActions {
                                Button(L("Delete", "删除"), role:.destructive) { model.delete(bookmark) }
                                Button(L("Edit", "编辑")) { draft = ConnectionDraft(bookmark) }.tint(.blue)
                            }
                        }
                    } header: { sectionHeading(L("Saved computers", "已保存的电脑")) }
                }
                Section {
                    ForEach(nearby) { device in
                        Button { draft = ConnectionDraft(device) } label: {
                            ComputerRow(name:device.name, detail:displayAddress(device.host, port: device.port), protocolName:device.protocol.title)
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint(L("Review connection details", "检查连接信息"))
                    }
                    if !discoveryEnabled {
                        NavigationLink { DiscoverySettings(model: model) } label: {
                            Label(L("Configure discovery", "设置设备发现"), systemImage: "wifi.slash")
                        }
                    } else if let error = discovery.error {
                        Text(error).font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                        Button(L("Try again", "重试")) { model.startDiscovery() }
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            Link(L("Open system settings", "打开系统设置"), destination: url)
                        }
                    } else if nearby.isEmpty {
                        HStack {
                            Image(systemName: "wifi").accessibilityHidden(true)
                            Text(L("No computers found", "未发现电脑"))
                                .font(.body)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .foregroundStyle(Color(.mobileSecondaryText))
                        .padding(.vertical, 4)
                    }
                } header: {
                    sectionHeading(L("Nearby computers", "附近的电脑"))
                } footer: {
                    if !discoveryEnabled {
                        Text(L("Discovery is off. Choose which protocols to look for on your network.", "发现已关闭。可选择要在本地网络中发现的协议。"))
                            .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                    } else if nearby.isEmpty && discovery.error == nil {
                        Text(L("Keep your computer on the same network with service broadcasting enabled, or add its address manually.",
                               "让电脑连接同一网络并开启服务广播，或手动添加地址。"))
                            .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                    }
                }
            }
            .listStyle(.insetGrouped)
            .listSectionSpacing(20)
            .contentMargins(.top, 12, for: .scrollContent)
            .modifier(MobileContentWidth())
            .navigationTitle("Removent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement:.topBarLeading) {
                    Button(L("Settings", "设置"), systemImage:"gearshape") { settings = true }
                }
                ToolbarItem(placement:.topBarTrailing) {
                    Button(L("Add connection", "添加连接"), systemImage:"plus") { draft = ConnectionDraft() }
                        .accessibilityIdentifier("addConnection")
                }
            }
            .sheet(item:$draft, onDismiss: connectAfterDismissal) { draft in
                ConnectionForm(model:model, draft:draft) { pendingConnection = $0 }
            }
            .sheet(isPresented:$settings) { SettingsView(model:model) }
            .fullScreenCover(isPresented:$model.presentingSession) { SessionView(model:model) }
        }
    }
    private var discoveryEnabled: Bool { model.discoverRemovent || model.discoverVNC || model.discoverRDP }
    private var welcome: some View {
        VStack(alignment: .leading, spacing: 20) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "desktopcomputer")
                    .font(.system(size: 28, weight: .regular)).foregroundStyle(.tint)
                    .frame(width: 36, height: 36).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Connect to your computer", "连接到你的电脑"))
                        .font(.headline).foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(L("Add an address, or choose a computer nearby.", "添加电脑地址，或选择附近的电脑。"))
                        .font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Button { draft = ConnectionDraft() } label: {
                Text(L("Add connection", "添加连接")).frame(maxWidth: .infinity)
            }
            .buttonStyle(PrimaryActionStyle()).controlSize(.large)
            .accessibilityIdentifier("emptyAddConnection")
        }
    }

    private func connectAfterDismissal() {
        guard let connection = pendingConnection else { return }
        pendingConnection = nil
        do { try model.connect(connection) } catch { model.error = error.localizedDescription }
    }
}

struct ComputerRow: View {
    let name: String
    let detail: String
    let protocolName: String
    @Environment(\.dynamicTypeSize) private var typeSize
    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: "desktopcomputer")
                .font(.title3).foregroundStyle(Color(.mobileSecondaryText))
                .frame(width: 28).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(name).foregroundStyle(.primary).font(.body.weight(.medium))
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { protocolTag; address }
                    VStack(alignment: .leading, spacing: 6) { protocolTag; address }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 4)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
    private var protocolTag: some View {
        Text(protocolName).font(.caption.weight(.medium))
            .padding(.horizontal, 8).padding(.vertical, 3)
            .foregroundStyle(Color(.mobileSecondaryText)).background(.quaternary, in: Capsule())
            .fixedSize()
    }
    private var address: some View {
        Text(detail).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.middle)
    }
}

/// Keep phone content full width and use a readable column in wide iPad sheets.
struct MobileContentWidth: ViewModifier {
    func body(content: Content) -> some View {
        content.frame(maxWidth: 720).frame(maxWidth: .infinity)
            .background(Color(uiColor: .systemGroupedBackground))
    }
}

struct ConnectionForm: View {
    @ObservedObject var model: ControllerModel
    @State var draft: ConnectionDraft
    var onConnect: (ConnectionDraft) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var failure: String?
    @State private var saveConnection = true
    @State private var connecting = false
    @State private var loadingCredentials = false
    @State private var keyboardVisible = false
    @State private var nativeCredentialFocused = false
    private enum Field: Hashable { case name, host, port, relayEndpoint, relayServerName, username, password, domain }
    @FocusState private var focused: Field?

    private var hasHost: Bool { !draft.host.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    private var editingField: Bool { focused != nil || nativeCredentialFocused || keyboardVisible }
    private var compactKeyboardBar: Bool { verticalSizeClass == .compact && editingField }
    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Form {
                    Section {
                        if typeSize.isAccessibilitySize {
                            protocolPicker.pickerStyle(.menu)
                        } else {
                            protocolPicker.pickerStyle(.segmented)
                        }
                        connectionField(L("Name", "名称"), field: .name) {
                            TextField(L("Optional", "选填"), text: $draft.name)
                                .accessibilityIdentifier("connectionName")
                        }
                        connectionField(draft.useRelay ? L("Room or connection code", "房间或连接码") : (draft.protocol == .removent ? L("Address or connection code", "地址或连接码") : L("Address", "地址")), field: .host) {
                            TextField(draft.useRelay ? "studio" : "mac.local", text: $draft.host)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                                .accessibilityIdentifier("connectionHost")
                        }
                        if !draft.useRelay && !draft.isPairingCode {
                            connectionField(L("Port", "端口"), field: .port) {
                                TextField(L("Port", "端口"), text: $draft.port)
                                    .keyboardType(.numberPad)
                                    .accessibilityIdentifier("connectionPort")
                            }
                        }
                    } header: { sectionHeading(L("Computer", "电脑")) }
                    if draft.protocol == .removent {
                        Section {
                            Picker(L("Quality ceiling", "画质上限"), selection: $draft.videoQuality) {
                                ForEach(VideoQuality.allCases) { quality in
                                    Text(quality.title).tag(quality)
                                }
                            }.accessibilityIdentifier("videoQuality")
                        }
                        Section {
                            Toggle(L("Connect through relay", "通过中继连接"), isOn: $draft.useRelay)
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
                                Toggle(L("Verify relay certificate", "验证中继证书"), isOn: $draft.verifyRelayCertificate)
                                    .accessibilityIdentifier("verifyRelayCertificate")
                                if !draft.verifyRelayCertificate {
                                    Text(L("The connection is encrypted, but the relay's identity is not verified.", "连接仍然加密，但不验证中继的身份。"))
                                        .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                                }

                            }
                        } header: { sectionHeading(L("Relay", "中继")) }
                    }
                    if draft.protocol != .removent || draft.useRelay {
                        Section {
                            if draft.protocol != .removent {
                                connectionField(L("Username", "用户名"), field: .username) {
                                    TextField(draft.protocol == .vnc ? L("Optional for VNC", "VNC 可选填") : L("Username", "用户名"), text: $draft.username)
                                        .textInputAutocapitalization(.never).autocorrectionDisabled().textContentType(.username)
                                }
                            }
                            if draft.hasSavedPassword {
                                Toggle(L("Change saved password", "修改已保存的密码"), isOn: $draft.replaceSavedPassword)
                                    .accessibilityIdentifier("replaceSavedPassword")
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
                                }
                                Toggle(L("Allow untrusted certificate", "允许不受信任的证书"), isOn: $draft.allowUntrustedCertificate)
                                    .accessibilityIdentifier("allowUntrustedCertificate")
                            }
                        } header: { sectionHeading(L("Authentication", "身份验证")) } footer: {
                            Text(draft.hasSavedPassword && !draft.replaceSavedPassword
                                ? L("The saved password is kept for this computer and account.", "将保留此电脑和账号已保存的密码。")
                                : (draft.useRelay ? L("Provided by the relay administrator, if required.", "仅在中继要求时填写，由管理员提供。") : L("Saved credentials are stored in Keychain.", "保存的凭据存放在系统钥匙串中。")))
                                .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                        }
                    }
                    NativeCredentialFields(credentials: $draft.nativeCredentials) {
                        nativeCredentialFocused = $0
                    }
                    Section {
                        Toggle(draft.isPairingCode ? L("Remember this computer", "记住此电脑") : L("Save connection", "保存连接"), isOn: $saveConnection)
                            .accessibilityIdentifier("saveConnection")
                    }
                }
                .scrollDismissesKeyboard(.interactively)

                VStack(spacing: 8) {
                    if let failure {
                        Label(failure, systemImage: "exclamationmark.circle")
                            .font(.footnote).foregroundStyle(.red).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12).padding(.vertical, 8)
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                            .accessibilityIdentifier("connectionError")
                    }
                    HStack(spacing: 10) {
                        Button(action: connect) {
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
            .navigationTitle(typeSize.isAccessibilitySize ? L("Connection", "连接") :
                draft.bookmarkID == nil ? L("Add connection", "添加连接") : L("Edit connection", "编辑连接"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("Cancel", "取消"), systemImage: "xmark") { dismiss() }.labelStyle(.iconOnly)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("Save", "保存"), systemImage: "checkmark") {
                        connecting = true; dismissKeyboard()
                        Task { @MainActor in
                            do {
                                try model.validate(draft)
                                try await model.saveNativeCredentials(draft)
                                try model.save(draft); dismiss()
                            } catch { failure = error.localizedDescription; connecting = false }
                        }
                    }.labelStyle(.iconOnly).disabled(!hasHost || connecting || loadingCredentials || draft.isPairingCode)
                        .accessibilityIdentifier("saveConnectionButton")
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
                keyboardVisible = true
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                keyboardVisible = false
            }
            .onChange(of: draft.protocol) { _, proto in
                draft.port = String(proto.port); draft.useRelay = false; draft.password = ""
                draft.username = ""; draft.domain = ""; draft.allowUntrustedCertificate = false
            }
            .onChange(of: draft.host) { _, _ in draft.hostFingerprint = "" }
            .onChange(of: draft.relayEndpoint) { _, _ in draft.relayFingerprint = ""; draft.hostFingerprint = "" }
            .onChange(of: draft.relayTransport) { _, _ in draft.relayFingerprint = "" }
            .onChange(of: draft.relayServerName) { _, _ in draft.relayFingerprint = "" }
            .onChange(of: draft.replaceSavedPassword) { _, _ in draft.password = "" }
            .task(id: draft.nativeCredentialScope) {
                draft.nativeCredentials = []; draft.nativeCredentialRequest = nil
                guard draft.bookmarkID != nil, draft.protocol == .removent, !draft.isPairingCode, hasHost else {
                    loadingCredentials = false; return
                }
                loadingCredentials = true
                let snapshot = draft
                do {
                    let credentials = try await model.loadNativeCredentials(snapshot)
                    guard !Task.isCancelled, draft.nativeCredentialScope == snapshot.nativeCredentialScope else { return }
                    draft.nativeCredentials = credentials
                    draft.nativeCredentialRequest = try snapshot.request(audio:false, clipboard:false)
                } catch {
                    guard !Task.isCancelled else { return }
                    failure = error.localizedDescription
                }
                loadingCredentials = false
            }
            .disabled(connecting)
        }
        .interactiveDismissDisabled(connecting)
    }
    private func connectionField<Content: View>(_ title: String, field: Field, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText)).accessibilityHidden(true)
            content().focused($focused, equals: field).accessibilityLabel(title)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
        .simultaneousGesture(TapGesture().onEnded { focused = field })
    }

    private var protocolPicker: some View {
        Picker(L("Protocol", "协议"), selection: $draft.protocol) {
            ForEach(ConnectionProtocol.allCases) { Text($0.title).tag($0) }
        }.disabled(draft.bookmarkID != nil)
    }
    private func dismissKeyboard() {
        focused = nil
        nativeCredentialFocused = false
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }
    private func connect() {
        connecting = true; dismissKeyboard()
        Task { @MainActor in
            do {
                try model.validate(draft)
                try await model.saveNativeCredentials(draft)
                if saveConnection && !draft.isPairingCode { try model.save(draft) }
                var submitted = draft; submitted.rememberAfterPairing = saveConnection
                onConnect(submitted)
                dismiss()
            } catch { failure = error.localizedDescription; connecting = false }
        }
    }
}

struct TouchModePicker: View {
    @Binding var mode: TouchMode
    var modes: [TouchMode] = TouchMode.desktopCases

    var body: some View {
        let title = L("Input mode", "输入方式")
        Menu {
            ForEach(modes, id: \.self) { option in
                Button {
                    mode = option
                } label: {
                    if option == mode {
                        Label(option.title, systemImage: "checkmark")
                    } else {
                        Text(option.title)
                    }
                }
                .accessibilityAddTraits(option == mode ? .isSelected : [])
            }
        } label: {
            LabeledContent {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Text(mode.title)
                        .fixedSize(horizontal: false, vertical: true)
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.caption.weight(.semibold))
                        .accessibilityHidden(true)
                }
                .foregroundStyle(.secondary)
            } label: {
                Label {
                    Text(title).foregroundStyle(.primary)
                } icon: {
                    Image(systemName: "hand.point.up.left").foregroundStyle(.tint)
                }
            }
            .contentShape(Rectangle())
        }
        .menuActionDismissBehavior(.enabled)
        .accessibilityLabel(Text(title))
        .accessibilityValue(Text(mode.title))
        .accessibilityIdentifier("touchModePicker")
    }
}

struct SettingsView: View {
    @ObservedObject var model: ControllerModel
    @Environment(\.dismiss) private var dismiss
    @AppStorage("touchMode") private var touchMode = TouchMode.direct

    var body: some View {
        NavigationStack {
            List {
                Section {
                    NavigationLink {
                        Form {
                            LabeledContent(L("Name", "名称"), value: UIDevice.current.name)
                            Section(L("Certificate fingerprint", "证书指纹")) {
                                Text(model.fingerprint).font(.callout.monospaced()).textSelection(.enabled)
                            }
                        }
                        .navigationTitle(L("This device", "本机"))
                    } label: {
                        HStack(spacing: 14) {
                            Image(systemName: UIDevice.current.userInterfaceIdiom == .pad ? "ipad" : "iphone")
                                .font(.title2.weight(.medium)).foregroundStyle(.tint)
                                .frame(width: 48, height: 48)
                                .background(.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 13))
                            VStack(alignment: .leading, spacing: 3) {
                                Text(UIDevice.current.name).font(.headline)
                                Text(L("Device identity", "本机身份")).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                            }
                        }.padding(.vertical, 6)
                    }
                }
                Section {
                    TouchModePicker(mode: $touchMode)
                    Toggle(isOn: $model.audioEnabled) { Label(L("Remote audio", "远程音频"), systemImage: "speaker.wave.2") }
                    Toggle(isOn: $model.clipboardEnabled) { Label(L("Text clipboard", "文本剪贴板"), systemImage: "doc.on.clipboard") }
                } header: { sectionHeading(L("Remote session", "远程会话")) } footer: {
                    Text(L("Audio and clipboard changes apply to the next connection.", "音频与剪贴板设置在下次连接时生效。"))
                        .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                }
                Section {
                    NavigationLink {
                        DiscoverySettings(model: model)
                    } label: { Label(L("LAN discovery", "局域网发现"), systemImage: "network") }
                    if let sync = model.cloudSync {
                        NavigationLink {
                            Form { MobileCloudSyncSection(sync: sync) }
                                .navigationTitle("iCloud")
                        } label: {
                            HStack {
                                Image(systemName: "icloud").foregroundStyle(.tint)
                                    .frame(minWidth: 24).accessibilityHidden(true)
                                Text("iCloud")
                                    .font(.body)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .accessibilityIdentifier("cloudSettings")
                    }
                } header: { sectionHeading(L("Connections", "连接")) }
                Section {
                    Link(destination: URL(string: L("https://removent.pwp.sh/privacy/", "https://removent.pwp.sh/zh/privacy/"))!) {
                        Label(L("Privacy policy", "隐私政策"), systemImage: "hand.raised")
                    }.tint(Color(.mobileLink)).accessibilityIdentifier("privacyPolicyLink")
                    Link(destination: URL(string: L("https://removent.pwp.sh/support/", "https://removent.pwp.sh/zh/support/"))!) {
                        Label(L("Support", "支持与反馈"), systemImage: "questionmark.circle")
                    }.tint(Color(.mobileLink)).accessibilityIdentifier("supportLink")
                    NavigationLink {
                        LicenseNoticesView()
                            .navigationTitle(L("Open-source licenses", "开源许可"))
                            .navigationBarTitleDisplayMode(.inline)
                    } label: {
                        Label(L("Open-source licenses", "开源许可"), systemImage: "doc.text")
                    }.accessibilityIdentifier("licenseNoticesButton")
                } header: { sectionHeading(L("About", "关于")) } footer: {
                    if let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String {
                        Text("Removent \(version)").font(.footnote).monospacedDigit().foregroundStyle(Color(.mobileSecondaryText))
                    }
                }
            }
            .listStyle(.insetGrouped)
            .modifier(MobileContentWidth())
            .navigationTitle(L("Settings", "设置"))
            .toolbar { ToolbarItem(placement: .confirmationAction) {
                Button(L("Done", "完成"), systemImage: "checkmark") { dismiss() }.labelStyle(.iconOnly)
            } }
        }
    }
}

private struct DiscoverySettings: View {
    @ObservedObject var model: ControllerModel

    var body: some View {
        Form {
            Section(L("Discover nearby computers", "发现附近电脑")) {
                Toggle("Removent", isOn: $model.discoverRemovent)
                Toggle("VNC", isOn: $model.discoverVNC)
                Toggle("RDP", isOn: $model.discoverRDP)
            }
        }
        .modifier(MobileContentWidth())
        .navigationTitle(L("LAN discovery", "局域网发现"))
    }
}

/// TextKit keeps the bundled acknowledgements scrollable without building one
/// enormous SwiftUI text layout. No network request is needed to read licenses.
struct LicenseNoticesView: UIViewRepresentable {
    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.adjustsFontForContentSizeCategory = true
        view.font = .preferredFont(forTextStyle: .body)
        view.textColor = .label
        view.backgroundColor = .systemBackground
        view.textContainerInset = UIEdgeInsets(top: 16, left: 12, bottom: 16, right: 12)
        view.accessibilityIdentifier = "licenseNotices"
        if let url = Bundle.main.url(forResource: "ThirdPartyNotices", withExtension: "txt") {
            view.text = try? String(contentsOf: url, encoding: .utf8)
        }
        return view
    }
    func updateUIView(_ view: UITextView, context: Context) {}
}

private func sectionHeading(_ title: String) -> some View {
    Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(Color(.mobileSecondaryText))
}

struct PrimaryActionStyle: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(configuration).buttonStyle(.glassProminent).tint(Color(.mobilePrimaryAction))
    }
}
