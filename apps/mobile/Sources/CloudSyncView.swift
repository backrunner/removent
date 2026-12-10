import SwiftUI
import UIKit

@MainActor
final class MobileAppDelegate: NSObject, UIApplicationDelegate {
    weak var sync: ConnectionSyncService?
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        application.registerForRemoteNotifications(); return true
    }
    func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any], fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void) {
        Task {
            guard let sync else { completionHandler(.noData); return }
            let previous = sync.status.last_success
            await sync.refresh(force: true)
            completionHandler(sync.status.last_success > previous ? .newData : .noData)
        }
    }
}

struct MobileCloudSyncSection: View {
    @ObservedObject var sync: ConnectionSyncService
    private var statusText: String {
        switch sync.status.code {
        case "off": return L("Off", "已关闭")
        case "waiting": return L("Waiting to sync", "等待同步")
        case "syncing": return L("Syncing…", "正在同步…")
        case "ready": return sync.status.pending > 0 ? L("Changes waiting to sync", "有更改待同步") : L("Up to date", "已同步")
        case "offline": return L("Waiting for a connection", "等待网络连接")
        case "quota": return L("iCloud storage is full", "iCloud 储存空间已满")
        case "account_unavailable": return L("Sign in to iCloud in Settings", "请在系统设置中登录 iCloud")
        case "configuration": return L("iCloud is unavailable in this build", "当前构建尚未配置 iCloud")
        case "upgrade_required": return L("Update Removent to continue syncing", "请更新 Removent 以继续同步")
        case "conflict": return L("Choose which changes to keep", "请选择要保留的更改")
        default: return L("Could not sync. Your local changes are saved.", "暂时无法同步，本机更改已保存。")
        }
    }
    var body: some View {
        Section {
            Toggle(isOn: Binding(get: { sync.status.enabled }, set: sync.setEnabled)) {
                Label(L("Sync saved connections", "同步已保存的连接"), systemImage: "icloud")
            }
                .accessibilityIdentifier("cloudSyncToggle")
            LabeledContent(L("Status", "状态"), value: statusText).accessibilityIdentifier("cloudSyncStatus")
            if sync.status.enabled {
                if sync.status.last_success > 0 {
                    LabeledContent(L("Last synced", "上次同步")) {
                        Text(Date(timeIntervalSince1970: sync.status.last_success), format: .dateTime.month().day().hour().minute())
                    }
                }
                if sync.status.pending > 0 {
                    LabeledContent(L("Pending changes", "待同步更改"), value: String(sync.status.pending))
                }
                Button(L("Sync now", "立即同步"), systemImage: "arrow.triangle.2.circlepath") { sync.retry() }
                    .disabled(sync.status.code == "syncing")
            }
            if let error = sync.localError { Text(error).foregroundStyle(.red).font(.footnote).textSelection(.enabled) }
        } header: { Text("iCloud") } footer: {
            Text(L("Share saved connections with Removent on your other devices using the same iCloud account. Passwords and device pairing stay on each device. Turning sync off keeps local connections.",
                   "通过同一 iCloud 账户，与其他设备上的 Removent 共享已保存的连接。密码和设备配对保留在各自设备上。关闭同步会保留本机连接。"))
        }
        if sync.status.enabled {
            ForEach(sync.status.conflicts) { conflict in
                Section(L("Conflicting changes", "更改冲突")) {
                    conflictVersion(L("This device", "本机"), connection: conflict.local)
                    Button(L("Keep this device's version", "保留本机版本")) { sync.resolve(conflict.id, keepLocal: true) }
                    conflictVersion("iCloud", connection: conflict.remote)
                    Button(L("Use iCloud version", "使用 iCloud 版本")) { sync.resolve(conflict.id, keepLocal: false) }
                }
            }
        }
    }

    private func conflictVersion(_ source: String, connection: CloudSyncConnection?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(source).font(.headline)
            if let connection {
                if !connection.name.isEmpty { Text(connection.name) }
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
                    if !relay.server_fingerprint.isEmpty {
                        LabeledContent(L("Relay fingerprint", "中继指纹"), value: relay.server_fingerprint)
                    }
                    if !relay.host_fingerprint.isEmpty {
                        LabeledContent(L("Host fingerprint", "主机指纹"), value: relay.host_fingerprint)
                    }
                }
            } else {
                Text(L("Deleted", "已删除")).foregroundStyle(.secondary)
            }
        }
        .font(.subheadline).padding(.vertical, 4)
    }
}
