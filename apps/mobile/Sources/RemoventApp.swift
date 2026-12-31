import SwiftUI

@main
struct RemoventApp: App {
    @StateObject private var model = ControllerModel()
    @Environment(\.scenePhase) private var phase
    var body: some Scene {
        WindowGroup {
            HomeView(model:model, discovery:model.discovery)
        }
        .onChange(of: phase, initial: true) { _, phase in
            model.handleScenePhase(phase)
        }
    }
}

struct HomeView: View {
    @ObservedObject var model: ControllerModel
    @ObservedObject var discovery: BonjourDiscovery
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var draft: ConnectionDraft?
    @State private var settings = false
    @State private var pendingConnection: ConnectionDraft?
    @State private var pendingEdit: ConnectionEditor?
    @State private var initialFormIssue: ConnectionIssue?
    @State private var pendingDeletion: Bookmark?
    @State private var deletionFailure: String?
    @State private var search = ""
    @State private var searching = false

    var body: some View {
        let computers = ComputerList(bookmarks: model.bookmarks, devices: discovery.devices, search: search)
        NavigationStack {
            List {
                if let error = model.error, !model.presentingSession {
                    Section {
                        Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red).textSelection(.enabled)
                        Button(L("Dismiss", "关闭提示")) { model.error = nil }
                    }
                }
                if model.bookmarks.isEmpty && !computers.filtered {
                    Section {
                        welcome
                            .listRowInsets(EdgeInsets(top: 20, leading: 20, bottom: 20, trailing: 20))
                            .listRowSeparator(.hidden)
                    }
                }
                if !computers.saved.isEmpty {
                    Section {
                        ForEach(computers.saved) { bookmark in
                            savedRow(bookmark, account: computers.account(for: bookmark))
                        }
                    } header: { sectionHeading(L("Saved computers", "已保存的电脑")) }
                }
                if computers.filtered && computers.saved.isEmpty && computers.nearby.isEmpty {
                    Section {
                        Label(L("No matching computers", "没有匹配的电脑"), systemImage: "magnifyingglass")
                            .foregroundStyle(Color(.mobileSecondaryText))
                        Button(L("Clear search", "清除搜索")) { search = "" }
                            .accessibilityIdentifier("clearComputerSearch")
                    }
                } else if !computers.filtered || !computers.nearby.isEmpty {
                    nearbySection(computers.nearby)
                }
            }
            .listStyle(.insetGrouped)
            .listSectionSpacing(20)
            .contentMargins(.top, 12, for: .scrollContent)
            .modifier(MobileContentWidth())
            .modifier(ComputerSearch(enabled: computers.canSearch, text: $search, presented: $searching))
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
            .alert(L("Delete connection?", "删除连接？"), isPresented: Binding(
                get: { pendingDeletion != nil },
                set: { if !$0 { pendingDeletion = nil } }
            ), presenting: pendingDeletion) { bookmark in
                Button(L("Delete", "删除"), role: .destructive) {
                    do { try model.delete(bookmark) }
                    catch { deletionFailure = error.localizedDescription }
                }
                Button(L("Cancel", "取消"), role: .cancel) {}
            } message: { bookmark in
                Text(bookmark.deletionMessage(account: computers.account(for: bookmark), sync: model.cloudSync?.status))
            }
            .alert(L("Check saved connections", "请检查已保存的连接"), isPresented: Binding(
                get: { deletionFailure != nil },
                set: { if !$0 { deletionFailure = nil } }
            )) {
                Button(L("OK", "好"), role: .cancel) {}
            } message: { Text(deletionFailure ?? "") }
            .sheet(item:$draft, onDismiss: connectAfterDismissal) { draft in
                ConnectionForm(model: model, draft: draft, initialIssue: initialFormIssue,
                               onEditSaved: { pendingEdit = .saved($0) }, onConnect: { pendingConnection = $0 })
            }
            .sheet(isPresented:$settings) { SettingsView(model:model) }
            .fullScreenCover(isPresented: $model.presentingSession, onDismiss: openPendingEdit) {
                SessionView(model: model) { editor in
                    pendingEdit = editor
                    model.disconnect()
                }
            }
        }
    }

    private func savedRow(_ bookmark: Bookmark, account: String?) -> some View {
        HStack(spacing: 6) {
            Button {
                open(bookmark)
            } label: {
                ComputerRow(name: bookmark.name, address: bookmark.address, protocolName: bookmark.protocol.title,
                            relay: bookmark.relay?.endpoint, account: account, reviewRequired: bookmark.credentials_review_required)
            }
            .accessibilityIdentifier("savedConnection-\(bookmark.id)")
            .buttonStyle(.plain)
            .accessibilityHint(bookmark.credentials_review_required ? L("Review connection details", "检查连接信息") : L("Connect to this computer", "连接到此电脑"))
            .contextMenu { bookmarkActions(bookmark) }
            Menu { bookmarkActions(bookmark) } label: {
                Image(systemName: "ellipsis.circle").font(.title3)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .tint(Color(.mobileLink))
            .accessibilityLabel(bookmark.actionsLabel(account: account))
            .accessibilityIdentifier("bookmarkActions-\(bookmark.id)")
        }
        .swipeActions(allowsFullSwipe: false) {
            Button(L("Delete", "删除")) { pendingDeletion = bookmark }.tint(.red)
            Button(L("Edit", "编辑")) { draft = ConnectionDraft(bookmark) }.tint(.blue)
        }
    }

    @ViewBuilder private func bookmarkActions(_ bookmark: Bookmark) -> some View {
        Button(L("Edit", "编辑"), systemImage: "pencil") { draft = ConnectionDraft(bookmark) }
        Button(L("Delete", "删除"), systemImage: "trash", role: .destructive) { pendingDeletion = bookmark }
    }

    private func open(_ bookmark: Bookmark) {
        if bookmark.credentials_review_required {
            draft = ConnectionDraft(bookmark)
            return
        }
        do { try model.connect(bookmark) }
        catch {
            let edit = ConnectionDraft(bookmark)
            let issue = ConnectionIssue.from(error, draft: edit)
            guard issue.field != nil else { model.error = issue.message; return }
            initialFormIssue = issue
            draft = edit
        }
    }

    private func openPendingEdit() {
        guard let pendingEdit else { return }
        self.pendingEdit = nil
        switch pendingEdit {
        case .temporary(let edit):
            draft = edit
        case .saved(let id):
            guard let bookmark = model.bookmarks.first(where: { $0.id == id }) else {
                model.error = L("This connection was removed. Add it again to connect.", "此连接已移除，请重新添加。")
                return
            }
            draft = ConnectionDraft(bookmark)
        }
    }

    private func nearbySection(_ nearby: [NearbyDevice]) -> some View {
        Section {
            ForEach(nearby) { device in
                Button { draft = ConnectionDraft(device) } label: {
                    ComputerRow(name: device.name, address: displayAddress(device.host, port: device.port),
                                protocolName: device.protocol.title)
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
                    if !typeSize.isAccessibilitySize {
                        Image(systemName: "wifi").accessibilityHidden(true)
                    }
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
    private var discoveryEnabled: Bool { model.discoverRemovent || model.discoverVNC || model.discoverRDP }
    private var welcome: some View {
        VStack(alignment: .leading, spacing: 20) {
            HStack(alignment: .top, spacing: 12) {
                if !typeSize.isAccessibilitySize {
                    Image(systemName: "desktopcomputer")
                        .font(.system(size: 28, weight: .regular)).foregroundStyle(.tint)
                        .frame(width: 36, height: 36).accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Connect to your computer", "连接到你的电脑"))
                        .font(.headline).foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(L("Enter an address or a 12-digit code, or select a nearby computer.", "输入地址或 12 位连接码，也可以选择附近的电脑。"))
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
        initialFormIssue = nil
        if pendingEdit != nil { openPendingEdit(); return }
        guard let connection = pendingConnection else { return }
        pendingConnection = nil
        do { try model.connect(connection) } catch { model.error = error.localizedDescription }
    }
}

/// Keep phone content full width and use a readable column in wide iPad sheets.
struct MobileContentWidth: ViewModifier {
    func body(content: Content) -> some View {
        content.frame(maxWidth: 720).frame(maxWidth: .infinity)
            .background(Color(uiColor: .systemGroupedBackground))
    }
}

struct TouchModePicker: View {
    @Binding var mode: TouchMode
    var modes: [TouchMode] = TouchMode.desktopCases
    @Environment(\.dynamicTypeSize) private var typeSize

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
            HStack(spacing: 12) {
                if !typeSize.isAccessibilitySize {
                    Image(systemName: "hand.point.up.left").foregroundStyle(.tint).frame(width: 24)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        Text(title).fixedSize()
                        Spacer(minLength: 0)
                        selection.fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title).fixedSize(horizontal: false, vertical: true)
                        selection
                    }
                }
                .lineLimit(nil)
                .foregroundStyle(Color(uiColor: .label))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .menuActionDismissBehavior(.enabled)
        .accessibilityLabel(Text(title))
        .accessibilityValue(Text(mode.title))
        .accessibilityIdentifier("touchModePicker")
    }

    private var selection: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(mode.title).fixedSize(horizontal: false, vertical: true)
            Image(systemName: "chevron.up.chevron.down")
                .font(.caption.weight(.semibold)).accessibilityHidden(true)
        }
        .foregroundStyle(Color(.mobileSecondaryText))
    }
}

struct SettingsView: View {
    @ObservedObject var model: ControllerModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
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
                            if !typeSize.isAccessibilitySize {
                                Image(systemName: UIDevice.current.userInterfaceIdiom == .pad ? "ipad" : "iphone")
                                    .font(.title2.weight(.medium)).foregroundStyle(.tint)
                                    .frame(width: 48, height: 48)
                                    .background(.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 13))
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text(UIDevice.current.name).font(.headline)
                                Text(L("Device identity", "本机身份")).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                            }
                        }.padding(.vertical, 6)
                    }
                }
                Section {
                    TouchModePicker(mode: $touchMode)
                    NavigationLink {
                        TouchGestureGuide(mode: touchMode)
                    } label: {
                        settingLabel(L("Touch gestures", "触控手势"), systemImage: "hand.draw")
                    }
                    SessionKeyboardSettings()
                    Toggle(isOn: $model.audioEnabled) {
                        settingLabel(L("Remote audio", "远程音频"), systemImage: "speaker.wave.2")
                    }
                    Toggle(isOn: $model.clipboardEnabled) {
                        settingLabel(L("Text clipboard", "文本剪贴板"), systemImage: "doc.on.clipboard")
                    }
                } header: { sectionHeading(L("Remote session", "远程会话")) } footer: {
                    Text(L("Audio and clipboard changes apply to the next connection.", "音频与剪贴板设置在下次连接时生效。"))
                        .font(.footnote).foregroundStyle(Color(.mobileSecondaryText))
                }
                Section {
                    NavigationLink {
                        DiscoverySettings(model: model)
                    } label: { settingLabel(L("LAN discovery", "局域网发现"), systemImage: "network") }
                    if let sync = model.cloudSync {
                        NavigationLink {
                            Form { MobileCloudSyncSection(sync: sync) }
                                .navigationTitle("iCloud")
                        } label: {
                            settingLabel("iCloud", systemImage: "icloud")
                        }
                        .accessibilityIdentifier("cloudSettings")
                    }
                } header: { sectionHeading(L("Connections", "连接")) }
                Section {
                    Link(destination: URL(string: L("https://removent.pwp.sh/privacy/", "https://removent.pwp.sh/zh/privacy/"))!) {
                        settingLabel(L("Privacy policy", "隐私政策"), systemImage: "hand.raised")
                    }.tint(Color(.mobileLink)).accessibilityIdentifier("privacyPolicyLink")
                    Link(destination: URL(string: L("https://removent.pwp.sh/support/", "https://removent.pwp.sh/zh/support/"))!) {
                        settingLabel(L("Support", "支持与反馈"), systemImage: "questionmark.circle")
                    }.tint(Color(.mobileLink)).accessibilityIdentifier("supportLink")
                    NavigationLink {
                        LicenseNoticesView()
                            .navigationTitle(L("Open-source licenses", "开源许可"))
                            .navigationBarTitleDisplayMode(.inline)
                    } label: {
                        settingLabel(L("Open-source licenses", "开源许可"), systemImage: "doc.text")
                    }.accessibilityIdentifier("licenseNoticesButton")
                } header: { sectionHeading(L("About", "关于")) } footer: {
                    if let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String {
                        Text("Removent \(version)").font(.footnote).monospacedDigit().foregroundStyle(Color(.mobileSecondaryText))
                    }
                }
            }
            .listStyle(.insetGrouped)
            .accessibilityIdentifier("settingsList")
            .modifier(MobileContentWidth())
            .navigationTitle(L("Settings", "设置"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) {
                Button(L("Done", "完成"), systemImage: "checkmark") { dismiss() }.labelStyle(.iconOnly)
            } }
        }
    }

    private func settingLabel(_ title: String, systemImage: String) -> some View {
        HStack(spacing: 12) {
            if !typeSize.isAccessibilitySize {
                Image(systemName: systemImage).foregroundStyle(.tint)
                    .frame(width: 24).accessibilityHidden(true)
            }
            Text(title).lineLimit(nil).fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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

func sectionHeading(_ title: String) -> some View {
    Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(Color(.mobileSecondaryText))
}

struct PrimaryActionStyle: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(configuration).buttonStyle(.glassProminent).tint(Color(.mobilePrimaryAction))
    }
}
