import Foundation
import Darwin

func displayAddress(_ host: String, port: Int) -> String {
    guard port > 0 else { return host }
    let address = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
    return "\(address):\(port)"
}

// Normalize only local strings supplied by bookmarks or Bonjour, never resolve
// arbitrary hosts or open discovery connections.
private func endpointHostKey(_ value: String) -> String {
    var host = value.trimmingCharacters(in: .whitespacesAndNewlines)
    if host.hasPrefix("[") && host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
    let parts = host.split(separator: "%", maxSplits: 1, omittingEmptySubsequences: false)
    let address = String(parts[0])
    var ipv6 = in6_addr()
    if inet_pton(AF_INET6, address, &ipv6) == 1 {
        var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        _ = inet_ntop(AF_INET6, &ipv6, &buffer, socklen_t(buffer.count))
        host = String(cString: buffer)
        if parts.count == 2 {
            let scope = String(parts[1])
            let index = UInt32(scope) ?? if_nametoindex(scope)
            host += "%" + (index == 0 ? scope : String(index))
        }
        return host
    }
    return host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "."))
}

enum ConnectionProtocol: String, CaseIterable, Codable, Identifiable {
    case removent, vnc, rdp
    var id: String { rawValue }
    var title: String { self == .removent ? "Removent" : rawValue.uppercased() }
    var port: Int { switch self { case .removent: 48688; case .vnc: 5900; case .rdp: 3389 } }
}

enum TouchMode: String, CaseIterable {
    case direct, trackpad, nativeTouch

    static let desktopCases: [TouchMode] = [.direct, .trackpad]

    var title: String {
        switch self {
        case .direct: L("Direct touch", "直接触控")
        case .trackpad: L("Trackpad", "触控板")
        case .nativeTouch: L("Touch screen", "屏幕触控")
        }
    }
}

enum MobileSystemAction: String, CaseIterable, Identifiable {
    case back
    case home
    case recents
    case notifications
    case lockScreen = "lock_screen"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .back: L("Back", "返回")
        case .home: L("Home", "主屏幕")
        case .recents: L("Recents", "最近任务")
        case .notifications: L("Notifications", "通知栏")
        case .lockScreen: L("Lock", "锁屏")
        }
    }

    var symbol: String {
        switch self {
        case .back: "chevron.backward"
        case .home: "house"
        case .recents: "square.stack"
        case .notifications: "bell"
        case .lockScreen: "lock"
        }
    }
}

enum VideoQuality: String, CaseIterable, Codable, Identifiable {
    case low, standard, high, ultra
    var id: String { rawValue }
    var title: String { switch self {
        case .low: L("Low", "低")
        case .standard: L("Standard", "标准")
        case .high: L("High (2K)", "高（2K）")
        case .ultra: L("Ultra (4K)", "超高（4K）")
    } }
    var range: String { switch self {
        case .low: "480–720p"
        case .standard: "540–1080p"
        case .high: "540–1440p"
        case .ultra: "540–2160p"
    } }
}

struct RelayRoute: Codable, Equatable {
    var endpoint: String
    var transport: String
    var server_name: String? = nil
    var accept_invalid_certificate: Bool? = nil
    var server_fingerprint: String
    var host_fingerprint: String
}

struct Bookmark: Codable, Identifiable {
    var video_quality: VideoQuality? = nil
    var id: String
    var name: String
    var `protocol`: ConnectionProtocol
    var host: String
    var port: Int
    var username: String
    var domain: String
    var accept_invalid_certificate: Bool
    var relay: RelayRoute?
    var credentials_review_required: Bool
    var password_hint: Bool
    var title: String { name.isEmpty ? address : name }
    var address: String { displayAddress(host, port: port) }

    func matches(_ device: NearbyDevice) -> Bool {
        relay == nil && `protocol` == device.protocol && port == device.port
            && ([device.host] + device.advertisedHosts).contains { endpointHostKey(host) == endpointHostKey($0) }
    }
}

struct NearbyDevice: Identifiable, Equatable {
    var id: String
    var name: String
    var host: String
    var port: Int
    var `protocol`: ConnectionProtocol
    var advertisedHosts: [String] = []
    var pairingLocator: String? = nil
    var pairingExpiresAt: TimeInterval? = nil
    var pairingIdentity: String? = nil
    var endpointKey: String { "\(`protocol`.rawValue):\(endpointHostKey(host)):\(port)" }

    static func visible(_ devices: [NearbyDevice], excluding bookmarks: [Bookmark]) -> [NearbyDevice] {
        var seen = Set<String>()
        return devices.filter { device in
            !bookmarks.contains { $0.matches(device) } && seen.insert(device.endpointKey).inserted
        }
    }
}

struct ConnectionDraft: Identifiable {
    var id = UUID()
    var videoQuality = VideoQuality.standard
    var bookmarkID: String?
    var name = ""
    var `protocol` = ConnectionProtocol.removent
    var host = ""
    var port = "48688"
    var username = ""
    var password = ""
    var domain = ""
    var allowUntrustedCertificate = false
    var useRelay = false
    var relayEndpoint = ""
    var relayTransport = "websocket"
    var relayServerName = ""
    var verifyRelayCertificate = true
    var relayFingerprint = ""
    var hostFingerprint = ""
    var replaceSavedPassword = false
    var rememberOnConnect = true
    private(set) var isTemporaryCorrection = false
    var nativeCredentials: [NativeCredential] = []
    var nativeCredentialRequest: [String: Any]?
    var nativeCredentialScope: [String] {
        [`protocol`.rawValue, host, port, String(useRelay), relayEndpoint, relayTransport,
         relayServerName, String(verifyRelayCertificate), relayFingerprint, hostFingerprint]
    }
    private var original: Bookmark?
    private var editableCredentialScope: [String]?

    init() {}
    init(_ device: NearbyDevice) {
        name = device.name; `protocol` = device.protocol; host = device.host; port = String(device.port)
    }
    init(_ bookmark: Bookmark) {
        original = bookmark
        videoQuality = bookmark.video_quality ?? .standard
        bookmarkID = bookmark.id; name = bookmark.name; `protocol` = bookmark.protocol
        host = bookmark.host; port = String(bookmark.port); username = bookmark.username
        domain = bookmark.domain; allowUntrustedCertificate = bookmark.accept_invalid_certificate
        if let relay = bookmark.relay {
            // Relay rooms use port zero on the wire. A switch to direct needs a valid default.
            port = String(bookmark.protocol.port)
            useRelay = true; relayEndpoint = relay.endpoint; relayTransport = relay.transport
            relayFingerprint = relay.server_fingerprint; hostFingerprint = relay.host_fingerprint
            relayServerName = relay.server_name ?? ""
            verifyRelayCertificate = !(relay.accept_invalid_certificate ?? false)
        }
        editableCredentialScope = nativeCredentialScope
    }

    /// Keep a correction form separate from the actual reconnect command. Reopening
    /// an unsaved destination cannot implicitly edit its source bookmark or password.
    func temporaryEditor() -> Self {
        var edit = self
        edit.id = UUID()
        edit.original = nil
        edit.bookmarkID = nil
        edit.rememberOnConnect = false
        edit.isTemporaryCorrection = true
        edit.replaceSavedPassword = false
        edit.password = ""
        edit.nativeCredentials = []
        edit.nativeCredentialRequest = nil
        edit.editableCredentialScope = nil
        if edit.isPairingCode { edit.host = "" }
        return edit
    }

    mutating func allowRejectedCredentialEdit() {
        editableCredentialScope = nativeCredentialScope
    }
    static func connectionCode(_ value: String) -> String? {
        let code = value.filter { !$0.isWhitespace && $0 != "-" }
        guard code.utf8.count == 12 && code.utf8.allSatisfy({ (48...57).contains($0) }) else { return nil }
        return code
    }
    var pairingCode: String? { `protocol` == .removent ? Self.connectionCode(host) : nil }
    var isPairingCode: Bool { pairingCode != nil }
    var title: String {
        if !name.isEmpty { return name }
        return isPairingCode ? L("Remote computer", "远程电脑") : trimmedHost
    }
    var canEditNativeCredentials: Bool {
        `protocol` == .removent && !isPairingCode && !trimmedHost.isEmpty
            && nativeCredentialScope == editableCredentialScope
    }
    var acceptsPassword: Bool { `protocol` != .removent || useRelay }
    var requiresCredentialReview: Bool { original?.credentials_review_required == true }
    var hasSavedPassword: Bool { acceptsPassword && original?.password_hint == true }
    var credentialID: String? {
        hasSavedPassword && !replaceSavedPassword && password.isEmpty ? bookmarkID : nil
    }
    func request(audio: Bool, clipboard: Bool) throws -> [String: Any] {
        let (host, port) = try destination()
        guard !useRelay || `protocol` == .removent else {
            throw MobileError.message(L("Relay requires Removent.", "中继连接需要使用 Removent 协议。"))
        }
        if `protocol` == .rdp && username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            throw ConnectionIssue(.username, L("Enter an RDP username.", "请输入 RDP 用户名。"))
        }
        var result: [String: Any] = ["protocol":`protocol`.rawValue, "host":host,
            "port":port, "username":username, "password":acceptsPassword ? password : "",
            "domain":domain, "accept_invalid_certificate":allowUntrustedCertificate,
            "audio":audio, "clipboard":clipboard, "video_quality":videoQuality.rawValue]
        if useRelay {
            result["relay"] = ["endpoint":relayEndpoint, "transport":relayTransport,
                "server_name":relayServerName, "accept_invalid_certificate":!verifyRelayCertificate,
                "server_fingerprint":relayTransport == "quic" ? relayFingerprint : "",
                "host_fingerprint":isPairingCode ? "" : hostFingerprint]
        }
        return result
    }
}

enum MobileError: LocalizedError {
    case message(String)
    var errorDescription: String? { if case .message(let message) = self { return message }; return nil }
}

func L(_ en: String, _ zh: String) -> String {
    Locale.preferredLanguages.first?.hasPrefix("zh") == true ? zh : en
}
