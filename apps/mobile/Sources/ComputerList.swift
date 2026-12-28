import SwiftUI

/// Deduplicate before filtering so a saved address never reappears under Nearby.
struct ComputerList {
    private struct RowIdentity: Hashable {
        let title: String
        let address: String
        let kind: ConnectionProtocol
    }

    let saved: [Bookmark]
    let nearby: [NearbyDevice]
    let filtered: Bool
    let canSearch: Bool
    private let accounts: [String: String]

    func account(for bookmark: Bookmark) -> String? { accounts[bookmark.id] }

    init(bookmarks: [Bookmark], devices: [NearbyDevice], search: String) {
        let visible = NearbyDevice.visible(devices, excluding: bookmarks)
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        filtered = !query.isEmpty
        canSearch = !bookmarks.isEmpty || !visible.isEmpty
        // Show a username only when the rows would otherwise be identical.
        // These are VNC/RDP bookmark fields, never credentials from Keychain.
        let groups = Dictionary(grouping: bookmarks.filter { $0.protocol != .removent }) {
            RowIdentity(title: $0.title, address: $0.address, kind: $0.protocol)
        }
        var labels: [String: String] = [:]
        for group in groups.values where group.count > 1 {
            let names = group.map { $0.domain.isEmpty ? $0.username : $0.domain + "\\" + $0.username }
            guard Set(names).count > 1 else { continue }
            for (entry, name) in zip(group, names) {
                labels[entry.id] = name.isEmpty ? L("No username", "未填用户名") : name
            }
        }
        accounts = labels
        guard !query.isEmpty else {
            saved = bookmarks
            nearby = visible
            return
        }
        func matches(_ name: String, _ address: String, _ kind: ConnectionProtocol) -> Bool {
            [name, address, kind.title].contains { $0.localizedStandardContains(query) }
        }
        saved = bookmarks.filter {
            matches($0.name, $0.address, $0.protocol) || $0.relay?.endpoint.localizedStandardContains(query) == true
        }
        nearby = visible.filter { matches($0.name, displayAddress($0.host, port: $0.port), $0.protocol) }
    }
}

struct ComputerRow: View {
    let name: String
    let address: String
    let protocolName: String
    var relay: String?
    var account: String?
    var reviewRequired = false
    @Environment(\.dynamicTypeSize) private var typeSize

    private var detail: String? {
        if let relay {
            return name.isEmpty ? relay : L("\(address) via \(relay)", "\(address)（经由 \(relay)）")
        }
        return name.isEmpty ? nil : address
    }

    var body: some View {
        HStack(spacing: 12) {
            if !typeSize.isAccessibilitySize {
                Image(systemName: "desktopcomputer")
                    .font(.title3).foregroundStyle(Color(.mobileSecondaryText))
                    .frame(width: 28).accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 5) {
                Text(name.isEmpty ? address : name).font(.body.weight(.medium))
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                    .truncationMode(name.isEmpty ? .middle : .tail)
                if let detail {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 6) { tagLabels; subtitle(detail) }.fixedSize()
                        VStack(alignment: .leading, spacing: 5) { tags; subtitle(detail) }
                    }
                } else {
                    tags
                }
                if let account {
                    Label(account, systemImage: "person")
                        .font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.middle)
                        .privacySensitive()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 4)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var tags: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) { tagLabels }
            VStack(alignment: .leading, spacing: 4) { tagLabels }
        }
    }

    @ViewBuilder private var tagLabels: some View {
        tag(protocolName)
        if relay != nil { tag(L("Relay", "中继")) }
        if reviewRequired { tag(L("Review", "待确认")) }
    }

    private func tag(_ title: String) -> some View {
        Text(title).font(.caption.weight(.medium))
            .padding(.horizontal, 8).padding(.vertical, 3)
            .foregroundStyle(.primary).background(Color(uiColor: .quaternarySystemFill), in: Capsule())
            .fixedSize(horizontal: false, vertical: true)
    }

    private func subtitle(_ text: String) -> some View {
        Text(text).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.middle)
    }
}

struct ComputerSearch: ViewModifier {
    let enabled: Bool
    @Binding var text: String
    @Binding var presented: Bool

    func body(content: Content) -> some View {
        if enabled || presented || !text.isEmpty {
            content.searchable(text: $text, isPresented: $presented,
                               placement: .navigationBarDrawer(displayMode: .always),
                               prompt: L("Name, address or protocol", "名称、地址或协议"))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
        } else {
            content
        }
    }
}

extension Bookmark {
    func actionsLabel(account: String?) -> String {
        if let account {
            return L("Actions for \(title), \(account)", "管理“\(title)”（\(account)）")
        }
        return L("Actions for \(title)", "管理“\(title)”")
    }

    func deletionMessage(account: String?, sync: CloudSyncStatus?) -> String {
        let route = relay.map { L("\(address) via \($0.endpoint)", "\(address)，经由 \($0.endpoint)") } ?? address
        let destination = name.isEmpty ? route : L("\(name) (\(route))", "\(name)（\(route)）")
        let target = account.map { L("“\(destination)” for \($0)", "账号“\($0)”对应的连接“\(destination)”") }
            ?? L("“\(destination)”", "“\(destination)”")
        let removal = password_hint
            ? L("This removes \(target) and its saved connection password.", "将移除\(target)及此连接保存的密码。")
            : L("This removes \(target) from your saved computers.", "将从已保存的电脑中移除\(target)。")
        if let sync, sync.account_available {
            if !sync.enabled {
                return removal + L(" Turning iCloud sync back on will also remove this connection from your other devices.",
                                   "重新开启 iCloud 同步后，其他设备也会移除此连接。")
            }
            return removal + L(" Other devices will also remove the connection when they sync with iCloud.",
                               "其他设备通过 iCloud 同步时也会移除此连接。")
        }
        return removal + L(" This can’t be undone.", "此操作无法撤销。")
    }
}
