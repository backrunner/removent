import SwiftUI
import AVFoundation
import Network

struct CertificatePrompt: Identifiable, Equatable {
    let id = UUID()
    let destination: String
    let relay: Bool
}

enum ConnectionEditor {
    case saved(String)
    case temporary(ConnectionDraft)
}

@MainActor
final class ControllerModel: ObservableObject {
    @Published var cloudSync: ConnectionSyncService?
    @Published var bookmarks: [Bookmark] = []
    @Published var presentingSession = false { didSet { updateDisplayLinkPaused() } }
    @Published var recovering = false
    @Published var reconnectingBanner = false
    @Published var networkOverlay = false
    @Published var networkOffline = false
    @Published var ready = false
    @Published var hostOS: RemoteHostOS = .macOS
    @Published var networkProfile: RemoteNetworkProfile = .normal
    @Published var supportsMediaPause = false
    @Published private(set) var textFocusSession: UUID?
    @Published private(set) var gamepadSession: UUID?
    @Published private(set) var supportsGamepad = false
    @Published private(set) var supportsLocalGamepad = false
    let gameInput = GamepadInput()
    @Published var isBackgrounded = false { didSet { updateDisplayLinkPaused() } }
    @Published var authenticationMode = "pairing_code"
    @Published var certificatePrompt: CertificatePrompt?
    var certificateDestination: String? { certificatePrompt?.destination }
    var confirmingRelay: Bool { certificatePrompt?.relay ?? false }
    @Published var needsPIN = false
    @Published var isConnecting = false
    @Published var status = ""
    @Published var error: String?
    @Published var sessionTitle = ""
    @Published private(set) var sessionBookmarkID: String?
    @Published private(set) var sessionFailure: SessionFailure?
    var savedCredentialsRejected: Bool { sessionFailure == .savedCredentials }
    var sessionBookmark: Bookmark? {
        guard let sessionBookmarkID else { return nil }
        return bookmarks.first { $0.id == sessionBookmarkID }
    }
    private var temporaryEditor: ConnectionDraft?
    var sessionEditor: ConnectionEditor? {
        if let sessionBookmark { return .saved(sessionBookmark.id) }
        guard var edit = temporaryEditor else { return nil }
        if savedCredentialsRejected { edit.allowRejectedCredentialEdit() }
        return .temporary(edit)
    }
    @Published var codec = ""
    @Published var remoteClipboard = false
    @Published var remoteAudio = false
    @Published var canRefresh = false
    @Published var isMobileHost = false
    @Published var frameSize = CGSize.zero
    @Published var fps = 0
    @Published var receivedFrames = 0
    @Published var fingerprint = ""
    @Published var muted = false { didSet { updateAudioOutput() } }
    @Published var audioEnabled = UserDefaults.standard.object(forKey: "audioEnabled") as? Bool ?? true {
        didSet { UserDefaults.standard.set(audioEnabled, forKey: "audioEnabled") }
    }
    @Published var clipboardEnabled = UserDefaults.standard.object(forKey: "clipboardEnabled") as? Bool ?? true {
        didSet { UserDefaults.standard.set(clipboardEnabled, forKey: "clipboardEnabled") }
    }
    @Published var discoverRemovent = UserDefaults.standard.object(forKey: "discoverRemovent") as? Bool ?? true {
        didSet { UserDefaults.standard.set(discoverRemovent, forKey: "discoverRemovent"); if servicesStarted { startDiscovery() } }
    }
    @Published var discoverVNC = UserDefaults.standard.object(forKey: "discoverVNC") as? Bool ?? false {
        didSet { UserDefaults.standard.set(discoverVNC, forKey: "discoverVNC"); if servicesStarted { startDiscovery() } }
    }
    @Published var discoverRDP = UserDefaults.standard.object(forKey: "discoverRDP") as? Bool ?? false {
        didSet { UserDefaults.standard.set(discoverRDP, forKey: "discoverRDP"); if servicesStarted { startDiscovery() } }
    }
    let discovery = BonjourDiscovery()
    var onFrame: ((CGImage) -> Void)?
    var onSurface: ((CVPixelBuffer, Int64, UInt64) -> Void)?
    var onCursor: ((RemoteCursorUpdate) -> Void)?
    var onTextFocus: ((RemoteTextFocus) -> Void)?
    private var lastPresentedPTS: Int64?
    private var lastPresentedTime: CFTimeInterval?
    private var presentationGaps: [Double] = []
    let managesServices: Bool
    var servicesStarted = false
    private(set) var handle: OpaquePointer?
    var credentialStoragePath: String?
    var generation: UInt64 = 0
    var displayLink: CADisplayLink?
    var retryCommand: [String: Any]?
    private var pendingInvitation: ConnectionDraft?
    private var sampleTime = CACurrentMediaTime()
    private var sampleFrames = 0
    var audioSampleRate: Double = 48000
    var audioChannels: Int = 2
    private var audioActive = false
    var backgroundTask: UIBackgroundTaskIdentifier = .invalid
    var backgroundKeepAliveLimit: Duration = .seconds(15)
    var backgroundKeepAliveTimer: Task<Void, Never>?
    var suspendedInBackground = false
    var wasActiveBeforeBackground = false
    var reconnectBannerTask: Task<Void, Never>?
    var pathMonitor: NWPathMonitor?
    let audio = RemoteAudio()
    private(set) var clipboardSync: ClipboardSyncController!

    init(
        storageDirectory: URL? = nil,
        startServices: Bool = true,
        pasteboard: PasteboardBridge? = nil,
        clipboardSettleDelay: Duration = .milliseconds(80),
        initialApplicationState: UIApplication.State? = nil
    ) {
        self.managesServices = startServices
        let launchedInBackground = startServices && (initialApplicationState ?? UIApplication.shared.applicationState) == .background
        self.isBackgrounded = launchedInBackground
        let initialAppState: ClipboardSyncController.AppForegroundState =
            launchedInBackground
            ? .backgroundOrReturning
            : .active
        let clipboardBridge: PasteboardBridge? = pasteboard ?? (startServices ? SystemPasteboardBridge() : nil)
        self.clipboardSync = ClipboardSyncController(
            bridge: clipboardBridge,
            observeNotifications: startServices,
            initialState: initialAppState,
            activationSettleDelay: clipboardSettleDelay
        ) { [weak self] text, generation in
            self?.syncLocalClipboard(text, generation: generation)
        }
        do {
            var directory = try storageDirectory ?? FileManager.default.url(for: .applicationSupportDirectory,
                in: .userDomainMask, appropriateFor: nil, create: true).appendingPathComponent("Removent", isDirectory: true)
            #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("--ui-testing") {
                directory = directory.appendingPathComponent("UITests", isDirectory: true)
                if ProcessInfo.processInfo.arguments.contains("--ui-testing-fresh") {
                    directory = directory.appendingPathComponent(UUID().uuidString, isDirectory: true)
                }
            }
            #endif
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                attributes: [.protectionKey:FileProtectionType.completeUntilFirstUserAuthentication])
            var values = URLResourceValues(); values.isExcludedFromBackup = true
            try directory.setResourceValues(values)
            var failure: UnsafeMutablePointer<CChar>?
            handle = rm_create(directory.path, UIDevice.current.name, &failure)
            if let failure { defer { rm_string_free(failure) }; throw MobileError.message(String(cString:failure)) }
            guard handle != nil else { throw MobileError.message("Controller unavailable") }
            credentialStoragePath = directory.path
            try reload()
            let storagePath = directory.path
            cloudSync = ConnectionSyncService(pollsExternalStorage: false) { command in
                let data = try JSONSerialization.data(withJSONObject: command)
                let input = String(decoding: data, as: UTF8.self)
                let response = try await Task.detached(priority: .utility) {
                    guard let result = rm_sync(storagePath, input) else { throw MobileError.message("Sync storage unavailable") }
                    defer { rm_string_free(result) }
                    return Data(String(cString: result).utf8)
                }.value
                guard let result = try JSONSerialization.jsonObject(with: response) as? [String: Any],
                      result["ok"] as? Bool == true, let value = result["value"] as? [String: Any] else {
                    throw MobileError.message(L("Couldn’t update saved connections. Check available storage and try again.",
                                                "无法更新已保存的连接，请检查可用储存空间后重试。"))
                }
                return value
            }
            cloudSync?.didChange = { [weak self] in
                do { try self?.reload() } catch { self?.error = error.localizedDescription }
            }
            guard startServices else { return }
            let target = DisplayTickTarget { [weak self] in self?.poll() }
            let link = CADisplayLink(target: target, selector: #selector(DisplayTickTarget.tick))
            link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 240, preferred: 240)
            link.isPaused = true
            link.add(to: .main, forMode: .common)
            displayLink = link
            guard !launchedInBackground else { return }
            startForegroundServices()
        } catch { self.error = error.localizedDescription }
    }

    deinit {
        backgroundKeepAliveTimer?.cancel()
        pathMonitor?.cancel()
        displayLink?.invalidate()
        if let handle { rm_destroy(handle) }
    }

    @discardableResult
    func call(_ command: [String: Any]) throws -> Any {
        guard let handle else { throw MobileError.message("Controller unavailable") }
        let data = try JSONSerialization.data(withJSONObject: command)
        guard let input = String(data:data, encoding:.utf8), let output = rm_call(handle, input) else {
            throw MobileError.message("Controller returned no result")
        }
        defer { rm_string_free(output) }
        let result = try JSONSerialization.jsonObject(with:Data(String(cString:output).utf8)) as? [String:Any]
        guard result?["ok"] as? Bool == true else {
            throw MobileError.message(result?["error"] as? String ?? "Controller failed")
        }
        return result?["value"] ?? NSNull()
    }

    func reload() throws {
        guard let result = try call(["op":"list"]) as? [String:Any], let connections = result["connections"] else {
            throw MobileError.message("Controller returned an invalid connection list")
        }
        bookmarks = try JSONDecoder().decode([Bookmark].self,
            from:JSONSerialization.data(withJSONObject:connections))
        fingerprint = result["fingerprint"] as? String ?? ""
    }
    @discardableResult
    func save(_ draft: ConnectionDraft) throws -> String {
        var command: [String:Any] = ["op":"save", "name":draft.name,
            "request":try draft.request(audio:audioEnabled, clipboard:clipboardEnabled)]
        if let id = draft.bookmarkID { command["id"] = id }
        else { command["insert_only"] = true }
        if let id = draft.credentialID { command["credential_id"] = id }
        let saved = try call(command) as? [String: Any]
        try reload()
        if let id = saved?["existing_id"] as? String {
            guard let existing = bookmarks.first(where: { $0.id == id }) else {
                throw MobileError.message(L("The saved connection changed. Please try again.", "已保存的连接有变动，请重试。"))
            }
            throw ExistingConnection(bookmark: existing)
        }
        if servicesStarted { cloudSync?.wake() }
        guard let id = saved?["id"] as? String else {
            throw MobileError.message(L("Check the list of saved computers before trying again.", "请先检查已保存的电脑列表，再重试。"))
        }
        return id
    }
    func validate(_ draft: ConnectionDraft) throws {
        var command: [String:Any] = ["op":"validate",
            "request":try draft.request(audio:audioEnabled, clipboard:clipboardEnabled)]
        if let id = draft.credentialID { command["credential_id"] = id }
        try call(command)
    }
    func delete(_ bookmark: Bookmark) throws {
        let confirmed = try JSONSerialization.jsonObject(with: JSONEncoder().encode(bookmark))
        let removed: Bool?
        do {
            removed = try call(["op": "delete_confirmed", "bookmark": confirmed]) as? Bool
        } catch {
            // Keychain cleanup can fail after the connection has been removed.
            try? reload()
            throw error
        }
        try reload()
        guard removed == true else {
            if bookmarks.contains(where: { $0.id == bookmark.id }) {
                throw MobileError.message(L("The connection changed and wasn’t deleted. Review the updated details before deleting it.",
                                            "连接信息有变动，未删除。请核对最新信息后再删除。"))
            }
            return
        }
        if servicesStarted { cloudSync?.wake() }
    }
    func connect(_ draft: ConnectionDraft) throws {
        var command: [String:Any] = ["op":"connect", "request":try draft.request(audio:audioEnabled, clipboard:clipboardEnabled)]
        if let id = draft.credentialID { command["credential_id"] = id }
        try begin(command, title:draft.title)
        pendingInvitation = draft.isPairingCode && draft.rememberOnConnect ? draft : nil
        sessionBookmarkID = draft.rememberOnConnect && !draft.isPairingCode ? draft.bookmarkID : nil
        temporaryEditor = sessionBookmarkID == nil ? draft.temporaryEditor() : nil
    }
    func connect(_ bookmark: Bookmark) throws {
        try begin(["op":"connect_saved", "id":bookmark.id, "audio":audioEnabled,
            "clipboard":clipboardEnabled], title:bookmark.title)
        pendingInvitation = nil
        temporaryEditor = nil
        sessionBookmarkID = bookmark.id
    }
    private func begin(_ command: [String:Any], title: String) throws {
        guard let result = try call(command) as? [String:Any], let value = result["generation"] as? NSNumber else {
            throw MobileError.message("Controller returned an invalid session")
        }
        generation = value.uint64Value
        endGamepadSession()
        textFocusSession = nil
        clipboardSync.resetForNewSession()
        retryCommand = command; sessionTitle = title; error = nil; sessionFailure = nil
        recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
        suspendedInBackground = false; wasActiveBeforeBackground = false
        ready = false; needsPIN = false; certificatePrompt = nil; isConnecting = true; frameSize = .zero; receivedFrames = 0; fps = 0
        lastPresentedPTS = nil; lastPresentedTime = nil; presentationGaps.removeAll(keepingCapacity:true)
        sampleFrames = 0; sampleTime = CACurrentMediaTime()
        codec = ""; remoteClipboard = false; remoteAudio = false; canRefresh = false; isMobileHost = false; hostOS = .macOS; supportsMediaPause = false; audio.stop()
        status = L("Connecting…", "正在连接…"); presentingSession = true
        UIApplication.shared.isIdleTimerDisabled = true
    }
    func retry() {
        guard let retryCommand else { return }
        do { try begin(retryCommand, title:sessionTitle) }
        catch {
            sessionFailure = nil
            self.error = error.localizedDescription
        }
    }
    func disconnect(dismiss: Bool = true) {
        endGamepadSession()
        let result = try? call(["op":"disconnect"]) as? [String:Any]
        generation = (result?["generation"] as? NSNumber)?.uint64Value ?? generation + 1
        textFocusSession = nil
        clipboardSync.sessionDidEnd()
        recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
        suspendedInBackground = false; wasActiveBeforeBackground = false
        endBackgroundKeepAlive()
        ready = false; needsPIN = false; certificatePrompt = nil; isConnecting = false; isMobileHost = false; supportsMediaPause = false; audio.stop()
        status = L("Disconnected", "连接已断开")
        UIApplication.shared.isIdleTimerDisabled = false
        if dismiss {
            presentingSession = false; error = nil; retryCommand = nil; pendingInvitation = nil
            sessionBookmarkID = nil; sessionFailure = nil; temporaryEditor = nil
        }
    }
    func confirmCertificate(_ accept: Bool, promptID: UUID? = nil) {
        guard let prompt = certificatePrompt, promptID == nil || promptID == prompt.id else { return }
        do {
            try call(["op":"confirm_certificate", "generation":generation, "accept":accept])
            certificatePrompt = nil
            if accept {
                isConnecting = true; status = L("Connecting…", "正在连接…")
            } else { disconnect(dismiss:false) }
        } catch { self.error = error.localizedDescription; certificatePrompt = nil }
    }
    func submitSystemAccount(username: String, password: String, remember: Bool = false) {
        do {
            let data = try JSONEncoder().encode(["username": username.trimmingCharacters(in: .whitespacesAndNewlines), "password": password])
            guard let payload = String(data: data, encoding: .utf8) else { return }
            submitPIN(payload, remember: remember)
        } catch { self.error = L("Check the username and password and try again.", "请检查用户名和密码后重试。") }
    }
    func submitPIN(_ pin: String, remember: Bool = false) {
        do {
            try call(["op":"pin", "generation":generation, "pin":pin, "remember":remember]); needsPIN = false
            isConnecting = true; error = nil
            status = authenticationMode == "pairing_code" ? L("Waiting for the computer…", "正在等待电脑确认…") : L("Authenticating…", "正在验证身份…")
        } catch { self.error = error.localizedDescription }
    }
    @discardableResult
    func sendClipboard(_ text: String) -> Bool {
        do {
            try call(["op":"clipboard", "generation":generation, "text":text])
            clipboardSync.noteManualLocalSend()
            error = nil
            return true
        } catch { self.error = error.localizedDescription; return false }
    }
    func syncLocalClipboard(_ text: String, generation: UInt64) {
        guard ready, !recovering, remoteClipboard, self.generation == generation else { return }
        _ = try? call(["op":"clipboard", "generation":generation, "text":text])
    }
    func takeRemoteClipboard(generation: UInt64) {
        guard ready, !recovering, remoteClipboard, self.generation == generation else { return }
        guard let result = try? call(["op":"take_remote_clipboard", "generation":generation]) as? [String:Any],
              let text = result["text"] as? String, !text.isEmpty else { return }
        clipboardSync.receiveRemoteText(text, generation: generation)
    }
    @discardableResult
    func copyRemoteClipboard() -> Bool {
        do {
            let result = try call(["op":"read_clipboard", "generation":generation]) as? [String:Any]
            guard let text = result?["text"] as? String, !text.isEmpty else {
                throw MobileError.message(L("The computer has not shared any text yet.", "电脑尚未共享文本。"))
            }
            if clipboardSync.hasBridge {
                clipboardSync.writeManualRemoteText(text)
            } else {
                UIPasteboard.general.string = text
            }
            error = nil; return true
        } catch { self.error = error.localizedDescription; return false }
    }
    private func endGamepadSession() {
        gameInput.stop(release: false)
        gamepadSession = nil
        supportsGamepad = false
        supportsLocalGamepad = false
    }

    func startDiscovery() {
        discovery.start(removent:discoverRemovent, vnc:discoverVNC, rdp:discoverRDP)
    }

    private var wantsAudioOutput: Bool {
        ready && remoteAudio && audioActive && !muted && !recovering && !isBackgrounded
    }

    func updateAudioOutput() {
        guard wantsAudioOutput else { audio.stop(); return }
        let current = generation
        Task { @MainActor [weak self] in
            guard let self, self.wantsAudioOutput, self.generation == current, let handle = self.handle else { return }
            do {
                try await self.audio.start(rate: self.audioSampleRate, channels: self.audioChannels,
                                           handle: handle, generation: current)
            } catch {
                guard self.wantsAudioOutput, self.generation == current else { return }
                self.error = L("Audio unavailable: ", "音频不可用：") + error.localizedDescription
            }
        }
    }

    func pollEventsOnly() {
        guard let handle else { return }
        for _ in 0..<32 {
            guard let raw = rm_poll_event(handle) else { break }
            let data = Data(String(cString:raw).utf8); rm_string_free(raw)
            if let event = try? JSONSerialization.jsonObject(with:data) as? [String:Any] { accept(event) }
        }
    }

    private func poll() {
        guard let handle, !isBackgrounded else { return }
        pollEventsOnly()
        clipboardSync.pollIfNeeded(now: CACurrentMediaTime())
        if let cursor = rm_take_cursor(handle) {
            let value = cursor.pointee
            if value.generation == generation {
                switch value.kind {
                case 0:
                    onCursor?(.default)
                case 2:
                    onCursor?(.hidden)
                case 1:
                    if let pixels = value.data, value.len > 0, value.width > 0, value.height > 0 {
                        let data = Data(bytes: pixels, count: value.len)
                        onCursor?(.bitmap(
                            width: Int(value.width),
                            height: Int(value.height),
                            hotspotX: Int(value.hotspot_x),
                            hotspotY: Int(value.hotspot_y),
                            rgba: data
                        ))
                    }
                default: break
                }
            }
            rm_cursor_free(cursor)
        }
        if let frame = rm_take_frame(handle) {
            let value = frame.pointee
            if value.generation == generation, let rawSurface = value.surface {
                let surface = Unmanaged<CVPixelBuffer>.fromOpaque(rawSurface).takeUnretainedValue()
                let size = CGSize(width:Int(value.width), height:Int(value.height))
                if frameSize != size { frameSize = size }
                onSurface?(surface, value.pts_us, value.generation)
                #if targetEnvironment(simulator)
                // Simulator FPS is delivery only; its Metal API has no actual
                // presentation callback. Physical devices use didPresent.
                sampleFrames += 1
                #endif
                rm_frame_free(frame)
            } else if value.generation == generation, let pixels = value.data, value.len > 0 {
                let provider = CGDataProvider(dataInfo:UnsafeMutableRawPointer(frame), data:pixels,
                    size:value.len) { info, _, _ in
                        if let info { rm_frame_free(info.assumingMemoryBound(to:RMFrame.self)) }
                    }
                if let provider, let image = CGImage(width:Int(value.width), height:Int(value.height),
                    bitsPerComponent:8, bitsPerPixel:32, bytesPerRow:Int(value.width) * 4,
                    space:CGColorSpaceCreateDeviceRGB(), bitmapInfo:[.byteOrder32Little,
                        CGBitmapInfo(rawValue:CGImageAlphaInfo.noneSkipFirst.rawValue)],
                    provider:provider, decode:nil, shouldInterpolate:true, intent:.defaultIntent) {
                    let size = CGSize(width:Int(value.width), height:Int(value.height))
                    if frameSize != size { frameSize = size }
                    onFrame?(image); sampleFrames += 1
                } else if provider == nil { rm_frame_free(frame) }
            } else { rm_frame_free(frame) }
        }
        let now = CACurrentMediaTime()
        if now - sampleTime >= 1 {
            fps = Int(Double(sampleFrames) / (now - sampleTime)); receivedFrames += sampleFrames
            if !presentationGaps.isEmpty {
                #if DEBUG
                presentationGaps.sort()
                let p95 = presentationGaps[(presentationGaps.count * 95 + 99) / 100 - 1]
                let p99 = presentationGaps[(presentationGaps.count * 99 + 99) / 100 - 1]
                NSLog("Removent actual presentation: fps=%d gap_p95_ms=%g gap_p99_ms=%g", fps, p95, p99)
                #endif
                presentationGaps.removeAll(keepingCapacity:true)
            }
            sampleFrames = 0; sampleTime = now
        }
    }
    func didPresent(pts: Int64, at: CFTimeInterval, generation: UInt64) {
        guard ready, self.generation == generation, at > 0, at.isFinite,
            lastPresentedPTS != pts, lastPresentedTime.map({ at > $0 }) ?? true else { return }
        if let previous = lastPresentedTime {
            if presentationGaps.count >= 1024 { presentationGaps.removeFirst() }
            presentationGaps.append((at - previous) * 1000)
        }
        lastPresentedPTS = pts; lastPresentedTime = at; sampleFrames += 1
    }
    func accept(_ event: [String:Any]) {
        guard (event["generation"] as? NSNumber)?.uint64Value == generation else { return }
        switch event["type"] as? String {
        case "resolve_pairing":
            guard let locator = event["locator"] as? String else { return }
            let current = generation
            Task { @MainActor [weak self] in
                guard let self else { return }
                do {
                    let device = try await BonjourDiscovery.resolvePairing(locator)
                    guard self.generation == current else { return }
                    try self.call(["op":"pairing_address", "generation":current, "host":device.host, "port":device.port])
                } catch {
                    guard self.generation == current else { return }
                    _ = try? self.call(["op":"pairing_address", "generation":current, "host":"", "port":0, "error":error.localizedDescription])
                }
            }
        case "certificate":
            guard let destination = event["destination"] as? String else { return }
            ready = false; recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
            certificatePrompt = CertificatePrompt(destination:destination, relay:event["relay"] as? Bool ?? false)
            needsPIN = false; isConnecting = false
            status = L("Confirm the first connection", "请确认首次连接")
        case "pin":
            ready = false; recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
            authenticationMode = event["mode"] as? String ?? "pairing_code"
            needsPIN = true; isConnecting = false
            switch authenticationMode {
            case "system_account": status = L("Enter the system username and login password of the account running Removent on the remote Mac", "输入远程 Mac 上运行 Removent 的系统用户名和登录密码")
            case "password": status = L("Enter the password configured on the computer", "输入电脑上设置的访问口令")
            case "otp": status = L("Enter the current code from your authenticator", "输入验证器中的当前动态验证码")
            default: status = L("Enter the PIN shown on the computer", "输入电脑上显示的配对码")
            }
        case "recovery":
            endGamepadSession()
            textFocusSession = nil
            recovering = true; audio.stop(); needsPIN = false; certificatePrompt = nil
            clipboardSync.sessionDidPause()
            networkOffline = event["offline"] as? Bool ?? false
            networkOverlay = event["visible"] as? Bool ?? false
            status = networkOffline ? L("Network disconnected", "网络已断开") : L("Reconnecting…", "正在重新连接…")
            if ready && !networkOverlay { scheduleReconnectBanner() }
            else { cancelReconnectBanner() }
        case "progress":
            let stage = event["stage"] as? String ?? "Connecting"
            let stages = ["Resolving":L("Finding computer…", "正在查找电脑…"),
                "Connecting":L("Connecting…", "正在连接…"), "Negotiating":L("Negotiating session…", "正在协商会话…"),
                "Authenticating":L("Authenticating…", "正在验证身份…"), "PreparingDesktop":L("Preparing desktop…", "正在准备桌面…"),
                "Reconnecting":L("Reconnecting…", "正在重新连接…"), "Pairing":L("Pairing…", "正在配对…")]
            status = stages[stage] ?? stage
            if !ready { isConnecting = true }
        case "ready":
            recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
            if let resolved = event["resolved"] as? [String:Any], var command = retryCommand, var request = command["request"] as? [String:Any] {
                request["host"] = resolved["host"]; request["port"] = resolved["port"]; request["relay"] = resolved["relay"]
                command["request"] = request; command.removeValue(forKey: "credential_id"); retryCommand = command
                if let host = resolved["host"] as? String, let port = resolved["port"] as? Int {
                    temporaryEditor?.host = host
                    if port > 0 { temporaryEditor?.port = String(port) }
                    temporaryEditor?.hostFingerprint = event["fingerprint"] as? String ?? ""
                }
            }
            ready = true; needsPIN = false; certificatePrompt = nil; isConnecting = false; error = nil; codec = event["codec"] as? String ?? ""
            if !isBackgrounded { UIApplication.shared.isIdleTimerDisabled = true }
            remoteClipboard = event["clipboard"] as? Bool ?? false
            remoteAudio = event["audio"] as? Bool ?? false
            canRefresh = event["refresh"] as? Bool ?? false
            isMobileHost = event["mobile_host"] as? Bool ?? false
            hostOS = RemoteHostOS.resolve(event["host_os"] as? String, codec: codec, isMobileHost: isMobileHost)
            supportsMediaPause = event["supports_media_pause"] as? Bool ?? false
            gamepadSession = UUID()
            supportsGamepad = event["gamepad"] as? Bool == true
            supportsLocalGamepad = event["local_gamepad"] as? Bool == true
            textFocusSession = event["supports_text_focus"] as? Bool == true ? UUID() : nil
            audioSampleRate = event["sample_rate"] as? Double ?? 48000
            audioChannels = event["channels"] as? Int ?? 2
            audioActive = false
            audio.stop()
            status = L("Connected", "已连接")
            if networkProfile != .normal {
                updateNetworkProfile(networkProfile, force: true)
            }
            if var draft = pendingInvitation, let resolved = event["resolved"] as? [String:Any], let host = resolved["host"] as? String, let port = resolved["port"] as? Int {
                pendingInvitation = nil
                // "Remember this computer" refers to the resolved host. A code
                // entered while editing another computer must not replace it.
                draft.bookmarkID = nil
                draft.host = host; draft.port = String(port); draft.hostFingerprint = event["fingerprint"] as? String ?? ""
                do {
                    sessionBookmarkID = try save(draft)
                    sessionTitle = draft.title
                } catch let existing as ExistingConnection {
                    // Pairing succeeded and the resolved destination was already remembered.
                    sessionBookmarkID = existing.bookmark.id
                    sessionTitle = existing.bookmark.title
                } catch { self.error = error.localizedDescription }
                if sessionBookmarkID != nil { temporaryEditor = nil }
            }
            clipboardSync.sessionDidBecomeReady(generation: generation, enabled: remoteClipboard)
        case "gamepad_unavailable":
            guard ready, !recovering else {return}
            if gameInput.configuration?.route == .native { gameInput.stop() }
            supportsGamepad = false
            error = L("The computer couldn't create a gamepad. Choose keyboard mapping in Game mode.",
                      "电脑无法创建手柄，请在游戏模式中选择键盘映射。")
        case "text_input_focus":
            guard ready, !recovering, !isBackgrounded, textFocusSession != nil,
                  let focus = RemoteTextFocus(bounds: event["bounds"]) else { return }
            onTextFocus?(focus)
        case "audio_activity":
            audioActive = event["active"] as? Bool ?? false
            updateAudioOutput()
        case "clipboard":
            takeRemoteClipboard(generation: generation)
        case "notice":
            error = event["code"] as? String == "keychain_read_failed"
                ? L("Could not read Keychain. Enter the credentials again.", "无法读取钥匙串，请重新输入凭据。")
                : L("Could not save credentials. Check Keychain access.", "无法保存凭据，请检查钥匙串权限。")
        case "closed":
            endGamepadSession()
            textFocusSession = nil
            recovering = false; cancelReconnectBanner(); networkOverlay = false; networkOffline = false
            clipboardSync.sessionDidEnd()
            ready = false; needsPIN = false; certificatePrompt = nil; isConnecting = false; isMobileHost = false; supportsMediaPause = false; audio.stop(); UIApplication.shared.isIdleTimerDisabled = false
            status = L("Disconnected", "连接已断开"); error = event["error"] as? String
            sessionFailure = (event["reason"] as? String).flatMap(SessionFailure.init(rawValue:))
            // Older closed events only carried this specific diagnostic.
            if sessionFailure == nil, error == "pairing failed: saved_native_credentials_failed" {
                sessionFailure = .savedCredentials
            }
            if savedCredentialsRejected { error = SessionFailure.savedCredentials.advice }
        default: break
        }
    }
}

@MainActor
private final class DisplayTickTarget: NSObject {
    private let action: () -> Void
    init(action: @escaping () -> Void) { self.action = action }
    @objc func tick() { action() }
}
