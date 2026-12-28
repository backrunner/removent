import Foundation

enum ConnectionField: Hashable {
    case name, host, port, relayEndpoint, relayServerName, username, password, domain
}

struct ExistingConnection: Error {
    let bookmark: Bookmark
}

/// The engine reports a reason separately from its diagnostic. Unknown failures
/// (including trust errors) keep the original explanation in plain sight.
enum SessionFailure: String {
    case network
    case savedCredentials = "saved_native_credentials_failed"
    case vncNetwork = "vnc_network"
    case vncAuthentication = "vnc_authentication"
    case inputTimeout = "input_timeout"

    var advice: String {
        switch self {
        case .savedCredentials:
            L("Saved credentials were rejected. Edit the connection to update them.",
              "已保存的凭据未通过验证，请编辑连接以更新凭据。")
        case .network:
            L("Check the address and port, then make sure the computer is online and accepting connections.",
              "请检查地址和端口，确认电脑已联网并允许远程连接。")
        case .vncNetwork:
            L("Check the address and port, then make sure screen sharing or VNC is on.",
              "请检查地址和端口，并确认电脑已开启屏幕共享或 VNC 服务。")
        case .vncAuthentication:
            L("Check the computer’s username and password, or use its dedicated VNC password.",
              "请检查电脑的用户名和密码，或使用这台电脑的 VNC 专用密码。")
        case .inputTimeout:
            L("The sign-in window expired. Reconnect to enter your credentials again.",
              "验证已超时，请重新连接并输入验证信息。")
        }
    }
}

/// Keep field errors actionable even when validation happens in the shared controller.
struct ConnectionIssue: LocalizedError {
    let field: ConnectionField?
    let message: String
    var errorDescription: String? { message }

    init(_ field: ConnectionField?, _ message: String) {
        self.field = field
        self.message = message
    }

    static func from(_ error: Error, draft: ConnectionDraft) -> Self {
        if let issue = error as? Self { return issue }
        switch error.localizedDescription {
        case "Enter a valid IP address or hostname" where draft.useRelay:
            return Self(.host, L("Use up to 64 letters, numbers, hyphens or underscores for the room.",
                                 "房间名请使用英文字母、数字、连字符或下划线，最多 64 个字符。"))
        case "Enter a valid IP address or hostname" where draft.trimmedHost.hasPrefix("removent://"):
            return Self(.host, L("Include the host and port, for example removent://mac.local:48688.",
                                 "请填写主机名和端口，例如 removent://mac.local:48688。"))
        case "Enter a valid IP address or hostname":
            return Self(.host, L("Enter a hostname or IP address, for example mac.local.",
                                 "请输入主机名或 IP 地址，例如 mac.local。"))
        case "connection.invalid_relay":
            return Self(.relayEndpoint, L("Enter a relay address with a port, for example removent://relay.example:443.",
                                          "请输入含端口的中继地址，例如 removent://relay.example:443。"))
        case "connection.invalid_relay_pin", "connection.invalid_host_fingerprint":
            return Self(nil, L("The stored certificate is invalid. Verify the destination before adding this connection again.",
                               "已保存的证书信息无效。请核实目标设备和中继地址，再重新添加连接。"))
        case "connection.invalid_sni":
            return Self(.relayServerName, L("Enter a hostname without a port, or leave SNI blank.",
                                            "请输入不含端口的主机名，或将 SNI 留空。"))
        case "The computer or account changed. Enter its password again.":
            return Self(.password, L("The destination or account changed. Turn on Change saved password and enter its password.",
                                     "连接目标或账号已更改。请开启“修改已保存的密码”，再输入对应的密码。"))
        case "Saved password unavailable; enter it again", "Saved password unavailable; edit this connection":
            return Self(.password, L("The saved password is unavailable. Turn on Change saved password to enter it again.",
                                     "无法读取密码。请开启“修改已保存的密码”，再输入密码。"))
        case "serialization: a bookmark for this endpoint already exists":
            return Self(.host, L("This connection already exists. Edit the saved entry or choose a different address.",
                                 "此连接已存在。请编辑已有连接，或改用其他地址。"))
        case "Saved connection was removed", "serialization: this bookmark was removed; create a new connection":
            return Self(nil, L("This connection was removed. Add it again to connect.", "此连接已移除，请重新添加。"))
        case "Name is too long":
            return Self(.name, L("Shorten the computer name and try again.", "请缩短电脑名称后重试。"))
        case "Connection field is too long":
            return Self(nil, L("A field is too long. Check the address and account details, then try again.",
                               "输入内容过长，请检查地址和账户信息后重试。"))
        default:
            return Self(nil, error.localizedDescription)
        }
    }
}

extension ConnectionDraft {
    var trimmedHost: String { host.trimmingCharacters(in: .whitespacesAndNewlines) }

    // Accept the same host:port notation displayed in the computer list. An unbracketed
    // IPv6 literal always denotes the whole host, even if its last component is decimal.
    private var hostAndPort: (host: String, port: String)? {
        let input = trimmedHost
        guard !useRelay, let separator = input.lastIndex(of: ":") else { return nil }
        let address = input[..<separator]
        let number = input[input.index(after: separator)...]
        guard !address.isEmpty, !number.isEmpty, number.utf8.allSatisfy({ (48...57).contains($0) }),
              !address.contains(":") || (address.hasPrefix("[") && address.hasSuffix("]")),
              !address.contains("/"), Self.connectionCode(String(address)) == nil else { return nil }
        return (String(address), String(number))
    }

    private var usesNativeURI: Bool {
        `protocol` == .removent && !useRelay && trimmedHost.hasPrefix("removent://")
    }

    var showsPort: Bool { !useRelay && !isPairingCode && !usesNativeURI && hostAndPort == nil }

    func destination() throws -> (host: String, port: Int) {
        guard !trimmedHost.isEmpty else {
            throw ConnectionIssue(.host, L("Enter a hostname or IP address.", "请输入主机名或 IP 地址。"))
        }
        // Pasted invitations can include nonbreaking spaces from a formatted message.
        if let pairingCode { return (pairingCode, useRelay ? 0 : `protocol`.port) }
        if useRelay { return (trimmedHost, 0) }
        // The controller validates the full URI, including its port.
        if usesNativeURI { return (trimmedHost, `protocol`.port) }
        let embedded = hostAndPort
        let number = embedded?.port ?? port.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let value = UInt16(number), value > 0 else {
            throw ConnectionIssue(embedded == nil ? .port : .host,
                                  L("Enter a port from 1 to 65535.", "请输入 1 到 65535 之间的端口号。"))
        }
        return (embedded?.host ?? trimmedHost, Int(value))
    }

    func nextField(after field: ConnectionField) -> ConnectionField? {
        var fields: [ConnectionField] = [.host]
        if showsPort { fields.append(.port) }
        fields.append(.name)
        if useRelay { fields += [.relayEndpoint, .relayServerName] }
        if `protocol` != .removent { fields.append(.username) }
        if acceptsPassword && (!hasSavedPassword || replaceSavedPassword) {
            fields.append(.password)
        }
        if `protocol` == .rdp { fields.append(.domain) }
        guard let index = fields.firstIndex(of: field) else { return nil }
        return fields.dropFirst(index + 1).first
    }
}
