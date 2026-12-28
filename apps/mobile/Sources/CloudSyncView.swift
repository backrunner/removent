import SwiftUI

struct MobileCloudSyncSection: View {
    @ObservedObject var sync: ConnectionSyncService
    @Environment(\.colorScheme) private var scheme
    @State private var pendingDeletion: CloudSyncConflict?
    @State private var resolving = false
    @State private var reviewChanges = false

    private var status: (title: String, color: Color, detail: String?) {
        let muted = Color(.mobileSecondaryText)
        let progress = Color(.mobileLink)
        let success = scheme == .dark ? Color.green : Color(red: 0.12, green: 0.45, blue: 0.21)
        let warning = scheme == .dark ? Color.orange : Color(red: 0.74, green: 0.19, blue: 0)
        switch sync.status.code {
        case "off": return (L("Off", "已关闭"), muted, nil)
        case "syncing": return (L("Syncing", "同步中"), progress, nil)
        case "ready" where sync.status.pending == 0: return (L("Up to date", "已同步"), success, nil)
        case "waiting", "ready": return (L("Pending", "待同步"), progress, nil)
        case "offline": return (L("Offline", "离线"), muted,
            L("Sync resumes when you’re back online.", "网络恢复后将继续同步。"))
        case "quota": return (L("Storage full", "空间已满"), warning,
            L("Free up space in iCloud, then try again.", "请清理 iCloud 储存空间后重试。"))
        case "account_unavailable",
             "conflict" where !sync.status.account_available:
            return (L("Signed out", "未登录"), warning,
                L("Sign in to iCloud in Settings to continue.", "请在系统设置中登录 iCloud 以继续同步。"))
        case "configuration": return (L("Unavailable", "不可用"), warning,
            L("iCloud is unavailable in this build. Your connections stay on this device.",
              "当前版本未配置 iCloud，连接将保存在本机。"))
        case "upgrade_required": return (L("Update required", "需要更新"), warning,
            L("Update Removent to continue syncing.", "请更新 Removent 以继续同步。"))
        case "conflict": return (L("Conflict", "有冲突"), warning,
            L("Compare the versions below and choose which changes to keep.", "请比较下方的版本，选择要保留的更改。"))
        default: return (L("Sync failed", "同步失败"), warning,
            L("Your local changes are saved. Try syncing again.", "本机更改已保存，请重新同步。"))
        }
    }

    var body: some View {
        let summary = status
        Section {
            Toggle(isOn: Binding(get: { sync.status.enabled }, set: sync.setEnabled)) {
                Label(L("Sync saved connections", "同步已保存的连接"), systemImage: "icloud")
            }
            .disabled(resolving)
            .accessibilityIdentifier("cloudSyncToggle")
            VStack(alignment: .leading, spacing: 8) {
                LabeledContent(L("Status", "状态")) {
                    Text(summary.title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(summary.color)
                        .padding(.horizontal, 10).padding(.vertical, 4)
                        .background(summary.color.opacity(0.1), in: Capsule())
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("cloudSyncStatus")
                }
                if let detail = summary.detail {
                    Text(detail).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("cloudSyncDetail")
                }
            }
            .padding(.vertical, 4)
            if sync.status.enabled {
                if let time = sync.status.lastSyncedTime {
                    LabeledContent(L("Last synced", "上次同步"), value: time)
                }
                if sync.status.pending > 0 {
                    LabeledContent(L("Pending changes", "待同步更改"), value: String(sync.status.pending))
                }
                if sync.status.canRetry {
                    Button { sync.retry() } label: {
                        Label(L("Sync now", "立即同步"), systemImage: "arrow.triangle.2.circlepath")
                            .frame(minHeight: 34)
                    }
                    .buttonStyle(.borderedProminent).tint(Color(.mobilePrimaryAction))
                    .disabled(resolving)
                    .accessibilityIdentifier("cloudSyncNow")
                    .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            if let error = sync.localError { Text(error).foregroundStyle(.red).font(.footnote).textSelection(.enabled) }
        } header: { Text("iCloud") } footer: {
            Text(L("Share saved connections with Removent on your other devices using the same iCloud account. Passwords and device pairing stay on each device. Turning sync off keeps local connections.",
                   "通过同一 iCloud 账户，与其他设备上的 Removent 共享已保存的连接。密码和设备配对保留在各自设备上。关闭同步会保留本机连接。"))
        }
        if sync.status.enabled && sync.status.account_available {
            ForEach(sync.status.conflicts) { conflict in
                Section {
                    conflictVersion(L("This device", "本机"), connection: conflict.local)
                    conflictVersion("iCloud", connection: conflict.remote)
                    if conflict.local != nil {
                        Button(L("Keep this device’s version", "保留本机版本")) { resolve(conflict, keepLocal: true) }
                            .accessibilityIdentifier("keepLocalVersion")
                    }
                    if conflict.remote != nil {
                        Button(L("Use iCloud version", "使用 iCloud 版本")) { resolve(conflict, keepLocal: false) }
                            .accessibilityIdentifier("useCloudVersion")
                    }
                    if conflict.local == nil || conflict.remote == nil {
                        Button(conflict.removalAction, role: .destructive) { pendingDeletion = conflict }
                            .accessibilityIdentifier("removeSyncVersion")
                    }
                } header: {
                    sectionHeading(L("Conflicting changes", "更改冲突"))
                } footer: {
                    if (conflict.local == nil) != (conflict.remote == nil) {
                        Text(L("Restoring a deleted connection may require you to sign in again.",
                               "恢复已删除的连接后，可能需要重新登录。"))
                            .foregroundStyle(Color(.mobileSecondaryText))
                    }
                }
                .disabled(resolving)
            }
            .alert(L("Delete connection?", "删除连接？"), isPresented: Binding(
                get: { pendingDeletion != nil },
                set: { if !$0 { pendingDeletion = nil } }
            ), presenting: pendingDeletion) { conflict in
                Button(conflict.removalAction, role: .destructive) { resolve(conflict, keepLocal: conflict.local == nil) }
                Button(L("Cancel", "取消"), role: .cancel) {}
            } message: { conflict in Text(conflict.removalMessage) }
            .alert(L("Connection changed", "连接有新的更改"), isPresented: $reviewChanges) {
                Button(L("OK", "好"), role: .cancel) {}
            } message: {
                Text(L("Review the latest versions before choosing which to keep.", "请重新比较最新的版本，再选择要保留的更改。"))
            }
        }
    }

    private func resolve(_ conflict: CloudSyncConflict, keepLocal: Bool) {
        guard !resolving else { return }
        resolving = true
        Task { @MainActor in
            defer { resolving = false }
            await sync.resolve(conflict, keepLocal: keepLocal)
            reviewChanges = sync.localError == nil && sync.status.conflicts.contains { $0.id == conflict.id }
        }
    }

    private func conflictVersion(_ source: String, connection: CloudSyncConnection?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(source).font(.headline)
            if let connection {
                if !connection.name.isEmpty { Text(connection.name).fixedSize(horizontal: false, vertical: true) }
                Text(ConnectionProtocol(rawValue: connection.protocol)?.title ?? connection.protocol)
                    .font(.caption.weight(.medium))
                    .padding(.horizontal, 8).padding(.vertical, 3).background(.quaternary, in: Capsule())
                LabeledContent(L("Address", "地址"), value: displayAddress(connection.host, port: connection.port))
                if !connection.username.isEmpty {
                    LabeledContent(L("Username", "用户名"), value: connection.domain.isEmpty ? connection.username : connection.domain + "/" + connection.username)
                }
                if let relay = connection.relay {
                    LabeledContent(L("Relay", "中继"), value: relay.endpoint)
                    LabeledContent(L("Transport", "传输方式"), value: relay.transport.uppercased())
                    if let name = relay.server_name, !name.isEmpty {
                        LabeledContent("SNI", value: name)
                    }
                    if !relay.server_fingerprint.isEmpty {
                        LabeledContent(L("Relay fingerprint", "中继指纹"), value: relay.server_fingerprint)
                    }
                    if !relay.host_fingerprint.isEmpty {
                        LabeledContent(L("Host fingerprint", "主机指纹"), value: relay.host_fingerprint)
                    }
                }
            } else {
                Text(L("Deleted", "已删除")).font(.caption.weight(.medium))
                    .padding(.horizontal, 8).padding(.vertical, 3).background(.quaternary, in: Capsule())
            }
        }
        .font(.subheadline).padding(.vertical, 4)
    }
}

extension CloudSyncStatus {
    var canRetry: Bool {
        enabled && !["syncing", "configuration", "upgrade_required", "conflict", "off"].contains(code)
    }

    var lastSyncedTime: String? {
        // An out-of-range timestamp is not a successful sync date.
        guard last_success > 0, last_success.isFinite, last_success < Date.distantFuture.timeIntervalSince1970 else { return nil }
        let date = Date(timeIntervalSince1970: last_success)
        let clock = DateFormatter()
        clock.locale = Locale(identifier: "en_US_POSIX")
        clock.dateFormat = "HH:mm"
        let time = clock.string(from: date)
        return Calendar.current.isDateInToday(date) ? time : date.formatted(date: .abbreviated, time: .omitted) + " " + time
    }
}

extension CloudSyncConflict {
    var removalAction: String {
        local == nil ? L("Delete from iCloud", "从 iCloud 删除") : L("Delete from this device", "从本机删除")
    }

    var removalMessage: String {
        guard let connection = local ?? remote else {
            return L("This connection will stay deleted on both devices.", "本机和 iCloud 将保留删除结果。")
        }
        let address = displayAddress(connection.host, port: connection.port)
        let title = connection.name.isEmpty ? address : L("\(connection.name) (\(address))", "\(connection.name)（\(address)）")
        if local == nil {
            return L("Deleting “\(title)” from iCloud also removes it from other devices when they sync.",
                     "从 iCloud 删除“\(title)”后，其他设备同步时也会移除此连接。")
        }
        return L("“\(title)” was deleted in iCloud. This removes the edited copy on this device.",
                 "iCloud 已删除“\(title)”。本机上修改过的版本也将被移除。")
    }
}
