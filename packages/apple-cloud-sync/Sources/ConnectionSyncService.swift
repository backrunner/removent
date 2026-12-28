import CloudKit
import Combine
import CryptoKit
import Foundation
#if os(macOS)
import Security
#endif

@MainActor
final class ConnectionSyncService: ObservableObject {
    @Published private(set) var status = CloudSyncStatus()
    @Published private(set) var localError: String?
    var didChange: (() -> Void)?
    private let call: SyncStoreCall
    private let pollsExternalStorage: Bool
    private var container: CKContainer?
    private var transport: CloudKitSyncTransport?
    private var scope: String?
    private var epoch: UInt64 = 0
    private var running = false
    private var busy = false
    private var timer: Timer?
    private var accountObserver: NSObjectProtocol?
    private var retryAfter = Date.distantPast
    private var lastFetch = Date.distantPast
    private var lastRetry: UInt64 = 0
    private var failures = 0
    private var refreshTask: Task<Void, Never>?
    private var controlTask: Task<Void, Never>?
    private var controlIntent: UInt64 = 0
    static let containerID = "iCloud.com.alkinum.removent"

    var isRunning: Bool { running }
    var hasActiveTimer: Bool { timer != nil }

    init(pollsExternalStorage: Bool = true, call: @escaping SyncStoreCall) {
        self.pollsExternalStorage = pollsExternalStorage
        self.call = call
    }
    deinit {
        timer?.invalidate()
        refreshTask?.cancel()
        controlTask?.cancel()
        if let accountObserver { NotificationCenter.default.removeObserver(accountObserver) }
    }

    func start() {
        if running {
            wake()
            return
        }
        running = true
        if accountObserver == nil {
            accountObserver = NotificationCenter.default.addObserver(forName: .CKAccountChanged, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in await self?.accountChanged() }
            }
        }
        updateTimer()
        scheduleRefresh(force: true)
    }

    func pause() {
        guard running || timer != nil || accountObserver != nil || transport != nil || refreshTask != nil else { return }
        running = false
        timer?.invalidate(); timer = nil
        if let accountObserver {
            NotificationCenter.default.removeObserver(accountObserver)
            self.accountObserver = nil
        }
        epoch &+= 1
        refreshTask?.cancel()
        let old = transport
        transport = nil
        if let old {
            Task { await old.cancel() }
        }
    }

    func wake() {
        guard running else { return }
        scheduleRefresh(force: true)
    }

    private func updateTimer() {
        let needsTimer = running && (pollsExternalStorage || status.enabled)
        if needsTimer {
            guard timer == nil else { return }
            timer = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.scheduleRefresh(force: false) }
            }
        } else {
            timer?.invalidate()
            timer = nil
        }
    }

    private func scheduleRefresh(force: Bool) {
        guard running else { return }
        if !force && busy { return }
        let previous = refreshTask
        let started = epoch
        refreshTask = Task { @MainActor [weak self] in
            if force {
                await previous?.value
            }
            guard let self, self.running, self.epoch == started, !Task.isCancelled else { return }
            await self.refresh(force: force)
        }
    }

    func setEnabled(_ enabled: Bool) {
        controlIntent &+= 1
        let intent = controlIntent
        let previous = controlTask
        // A late cancellation must not overwrite the user's more recent toggle.
        controlTask = Task {
            await previous?.value
            guard intent == controlIntent else { return }
            do {
                epoch &+= 1
                let old = transport; transport = nil; scope = nil
                await old?.cancel()
                refreshTask?.cancel()
                await refreshTask?.value
                guard intent == controlIntent else { return }
                try await update(["op": "enable", "enabled": enabled])
                retryAfter = .distantPast
                failures = 0
                localError = nil
                updateTimer()
                if running && enabled {
                    scheduleRefresh(force: true)
                    await refreshTask?.value
                }
            } catch {
                guard intent == controlIntent else { return }
                localError = error.localizedDescription
            }
        }
    }
    func retry() {
        Task {
            do {
                try await update(["op": "retry"])
                retryAfter = .distantPast
                if running { scheduleRefresh(force: true) }
            } catch { localError = error.localizedDescription }
        }
    }
    func resolve(_ conflict: CloudSyncConflict, keepLocal: Bool) async {
        do {
            try await update(["op": "resolve_if_unchanged", "id": conflict.id, "keep_local": keepLocal,
                              "local_revision": conflict.local_revision, "remote_revision": conflict.remote_revision])
            localError = nil
            didChange?()
            if running { scheduleRefresh(force: true) }
        } catch { localError = error.localizedDescription }
    }
    private func update(_ command: [String: Any]) async throws {
        let result = try await call(command)
        status = try JSONDecoder().decode(CloudSyncStatus.self, from: JSONSerialization.data(withJSONObject: result))
    }
    private func accountChanged() async {
        guard running else { return }
        epoch &+= 1; scope = nil
        let old = transport; transport = nil
        await old?.cancel()
        refreshTask?.cancel()
        await refreshTask?.value
        guard running else { return }
        // Preserve the old profile separately before binding any new account.
        do { try await update(["op": "suspend"]); didChange?() }
        catch { localError = error.localizedDescription }
        retryAfter = .distantPast
        scheduleRefresh(force: true)
    }
    private func configuration() throws -> String {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("--ui-testing") { throw ConnectionSyncError.configuration }
        #endif
        #if os(macOS)
        guard let task = SecTaskCreateFromSelf(nil),
              let containers = SecTaskCopyValueForEntitlement(task, "com.apple.developer.icloud-container-identifiers" as CFString, nil) as? [String],
              containers.contains(Self.containerID),
              let environment = SecTaskCopyValueForEntitlement(task, "com.apple.developer.icloud-container-environment" as CFString, nil) as? String,
              ["Development", "Production"].contains(environment) else { throw ConnectionSyncError.configuration }
        return environment
        #else
        guard let environment = Bundle.main.object(forInfoDictionaryKey: "RemoventCloudKitEnvironment") as? String,
              ["Development", "Production"].contains(environment) else { throw ConnectionSyncError.configuration }
        return environment
        #endif
    }

    func refresh(force: Bool = false) async {
        let started = epoch
        guard running, !busy else { return }
        busy = true; defer { busy = false }
        do {
            try await update(["op": "status"])
            updateTimer()
            guard running, started == epoch else { return }
            guard status.enabled else {
                let old = transport; transport = nil; scope = nil
                await old?.cancel()
                return
            }
            let retryRequested = status.retry != lastRetry
            lastRetry = status.retry
            if retryRequested { retryAfter = .distantPast }
            guard Date() >= retryAfter else { return }
            guard force || retryRequested || status.pending > 0 || Date().timeIntervalSince(lastFetch) > 300 else { return }
            let environment = try configuration()
            if container == nil { container = CKContainer(identifier: Self.containerID) }
            guard let container else { throw ConnectionSyncError.configuration }
            guard try await container.accountStatus() == .available else {
                guard running, started == epoch else { return }
                epoch &+= 1
                let old = transport; transport = nil; scope = nil
                await old?.cancel()
                try await update(["op": "suspend"]); didChange?(); return
            }
            let user = try await container.userRecordID()
            guard running, started == epoch else { return }
            let account = SHA256.hash(data: Data(user.recordName.utf8)).map { String(format: "%02x", $0) }.joined()
            let current = Self.containerID + "/" + environment + "/" + account
            if scope != current {
                let old = transport; transport = nil
                await old?.cancel()
                try await update(["op": "bind", "scope": current])
                scope = current; didChange?()
            }
            guard running, started == epoch else { return }
            let store = CloudSyncStore(call: call, scope: current, isCurrent: { [weak self] in
                self?.running == true && self?.epoch == started && self?.scope == current && self?.status.enabled == true
            })
            if transport == nil {
                let state = try await store.snapshot()["engine_state"] as? String
                guard running, started == epoch else { return }
                transport = try CloudKitSyncTransport(database: container.privateCloudDatabase, store: store, serialized: state)
            }
            try await update(["op": "report", "scope": current, "code": "syncing"])
            guard running, started == epoch else { return }
            try await transport?.synchronize()
            guard running, started == epoch else { return }
            try await update(["op": "report", "scope": current, "code": "ready"])
            lastFetch = Date(); failures = 0; localError = nil; didChange?()
        } catch {
            guard running, started == epoch, !Task.isCancelled else { return }
            let old = transport; transport = nil
            await old?.cancel()
            failures = min(failures + 1, 8)
            let suggested = (error as? CKError)?.retryAfterSeconds ?? 0
            retryAfter = Date().addingTimeInterval(max(suggested, min(300, pow(2, Double(failures)) * 5)))
            var report: [String: Any] = ["op": "report", "code": syncErrorCode(error)]
            if let scope { report["scope"] = scope }
            // Local storage failures stay visible; never claim a successful sync.
            do { try await update(report) } catch { localError = error.localizedDescription }
        }
    }
}
