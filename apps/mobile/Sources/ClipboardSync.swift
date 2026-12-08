import Foundation
import SwiftUI
import UIKit

/// Thread-safe bridge to the iOS system pasteboard (`UIPasteboard.general`).
/// Abstracted behind a protocol so unit tests can exercise bidirectional sync
/// deterministically without mutating the shared simulator pasteboard.
protocol PasteboardBridge: AnyObject, Sendable {
    var changeCount: Int { get }
    var hasStrings: Bool { get }
    func readString() -> String?
    @discardableResult
    func writeString(_ text: String) -> Int
}

final class SystemPasteboardBridge: PasteboardBridge, @unchecked Sendable {
    private let pasteboard: UIPasteboard

    init(pasteboard: UIPasteboard = .general) {
        self.pasteboard = pasteboard
    }

    var changeCount: Int { pasteboard.changeCount }
    var hasStrings: Bool { pasteboard.hasStrings }
    func readString() -> String? { pasteboard.string }

    @discardableResult
    func writeString(_ text: String) -> Int {
        pasteboard.string = text
        return pasteboard.changeCount
    }
}

/// Coordinates timely, loop-free bidirectional text clipboard sync between iOS
/// `UIPasteboard.general` and an active Removent native session.
///
/// Key iOS behaviors handled explicitly:
/// - All `UIPasteboard` IPC runs on a dedicated serial background queue so
///   `CADisplayLink` video rendering never stalls on `pasteboardd`, Universal
///   Clipboard fetches, or the iOS 16+ "Allow Paste" confirmation dialog.
/// - Remote → iOS writes run immediately while foregrounded (including during
///   active → inactive app switching) and record the post-write `changeCount`
///   on the same serial queue to prevent echo loops.
/// - Remote updates arriving while backgrounded (or returning from background)
///   are deferred until `.active` and only applied if the local pasteboard did
///   not change while away (so text copied in another app wins cleanly).
/// - Local → Remote reads check metadata (`changeCount` + `hasStrings`) first,
///   avoiding prompts for non-text items and remembering declined `changeCount`s
///   so tapping "Don't Allow" never re-prompts for the same item.
@MainActor
final class ClipboardSyncController {
    nonisolated static let maxClipboardBytes = 4 * 1024 * 1024

    enum AppForegroundState: Equatable {
        case active
        case inactiveLeaving
        case backgroundOrReturning
    }

    /// State owned exclusively by `queue` (never accessed from MainActor).
    private final class QueueState: @unchecked Sendable {
        var lastObservedChangeCount: Int?
        var suppressedChangeCount: Int?
        var lastDeclinedChangeCount: Int?
    }

    private let queue = DispatchQueue(label: "com.alkinum.removent.clipboard", qos: .userInitiated)
    private let queueState = QueueState()
    private let bridge: PasteboardBridge?
    private let onLocalText: (String, UInt64) -> Void
    private let activationSettleDelay: Duration
    private let pollInterval: CFTimeInterval

    private var sessionActive = false
    private var sessionGeneration: UInt64 = 0
    private var foregroundState: AppForegroundState
    private var pendingRemoteText: String?
    private var localReadInFlight = false
    private var remoteEpoch: UInt64 = 0
    private var activationTask: Task<Void, Never>?
    private var lastPollCheckTime: CFTimeInterval = 0
    private var changeObserver: NSObjectProtocol?

    init(
        bridge: PasteboardBridge?,
        observeNotifications: Bool = true,
        initialState: AppForegroundState = .active,
        activationSettleDelay: Duration = .milliseconds(80),
        pollInterval: CFTimeInterval = 0.25,
        onLocalText: @escaping (String, UInt64) -> Void
    ) {
        self.bridge = bridge
        self.foregroundState = initialState
        self.activationSettleDelay = activationSettleDelay
        self.pollInterval = pollInterval
        self.onLocalText = onLocalText
        if observeNotifications, bridge != nil {
            changeObserver = NotificationCenter.default.addObserver(
                forName: UIPasteboard.changedNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.handlePasteboardChangedNotification()
                }
            }
        }
    }

    deinit {
        activationTask?.cancel()
        if let observer = changeObserver {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    /// Called when starting a brand-new user-initiated connection (not on
    /// seamless background recovery of an existing session).
    func resetForNewSession() {
        sessionActive = false
        pendingRemoteText = nil
        activationTask?.cancel()
        activationTask = nil
        remoteEpoch &+= 1
        let state = queueState
        queue.async {
            // Preserve `lastDeclinedChangeCount` across sessions so a declined
            // pasteboard item never re-prompts until the user copies something new.
            state.lastObservedChangeCount = nil
            state.suppressedChangeCount = nil
        }
    }

    /// Called when a session temporarily enters recovery/reconnection.
    /// Keeps `lastObservedChangeCount` intact so only copies made during
    /// downtime are pushed after reconnection succeeds.
    func sessionDidPause() {
        sessionActive = false
        activationTask?.cancel()
        activationTask = nil
    }

    /// Called when a session ends or disconnects.
    func sessionDidEnd() {
        sessionActive = false
        pendingRemoteText = nil
        activationTask?.cancel()
        activationTask = nil
        remoteEpoch &+= 1
    }

    /// Called when a session emits `"ready"`.
    func sessionDidBecomeReady(generation: UInt64, enabled: Bool) {
        sessionGeneration = generation
        sessionActive = enabled
        guard enabled else {
            pendingRemoteText = nil
            activationTask?.cancel()
            activationTask = nil
            return
        }
        if foregroundState == .active {
            scheduleSyncCheck(delay: false)
        }
    }

    /// Called when SwiftUI `scenePhase` or UIKit lifecycle transitions.
    func updateForegroundState(_ next: AppForegroundState) {
        let previous = foregroundState
        foregroundState = next
        switch next {
        case .active:
            if previous != .active && sessionActive {
                scheduleSyncCheck(delay: true)
            }
        case .inactiveLeaving, .backgroundOrReturning:
            activationTask?.cancel()
            activationTask = nil
        }
    }

    /// Convenience transition matching SwiftUI `ScenePhase`.
    func handleScenePhase(_ phase: ScenePhase) {
        switch phase {
        case .active:
            updateForegroundState(.active)
        case .inactive:
            if foregroundState == .active {
                updateForegroundState(.inactiveLeaving)
            } else {
                updateForegroundState(.backgroundOrReturning)
            }
        case .background:
            updateForegroundState(.backgroundOrReturning)
        @unknown default:
            break
        }
    }

    /// Called when the remote host sends updated clipboard text.
    func receiveRemoteText(_ text: String, generation: UInt64) {
        guard sessionActive, generation == sessionGeneration, !text.isEmpty,
              text.utf8.count <= Self.maxClipboardBytes, let bridge else { return }
        remoteEpoch &+= 1
        switch foregroundState {
        case .active, .inactiveLeaving:
            pendingRemoteText = nil
            writeRemoteText(text, using: bridge)
        case .backgroundOrReturning:
            // Defer until `.active` so a copy made in another app while away is
            // never overwritten before `changeCount` can be compared.
            pendingRemoteText = text
        }
    }

    /// Called when the user explicitly taps "Copy computer clipboard" in the
    /// clipboard sheet; writes through the same serial queue to suppress echo.
    func writeManualRemoteText(_ text: String) {
        guard let bridge, !text.isEmpty else { return }
        remoteEpoch &+= 1
        pendingRemoteText = nil
        writeRemoteText(text, using: bridge)
    }

    /// Called when the user manually sends text from the clipboard sheet.
    func noteManualLocalSend() {
        pendingRemoteText = nil
    }

    /// Periodic lightweight `changeCount` poll called from `ControllerModel.poll()`.
    /// Detects Universal Clipboard and iPad Split View / Slide Over copies that
    /// may not trigger `UIPasteboard.changedNotification` or `scenePhase` changes.
    func pollIfNeeded(now: CFTimeInterval) {
        guard sessionActive, foregroundState == .active, !localReadInFlight, let bridge else { return }
        guard now - lastPollCheckTime >= pollInterval else { return }
        lastPollCheckTime = now
        performSyncCheck(using: bridge)
    }

    /// Triggered by `UIPasteboard.changedNotification`.
    func handlePasteboardChangedNotification() {
        guard sessionActive, foregroundState == .active, let bridge else { return }
        performSyncCheck(using: bridge)
    }

    var hasBridge: Bool { bridge != nil }

    /// Drain pending serial-queue work in unit tests.
    func waitForIdleForTesting() async {
        if let task = activationTask {
            await task.value
        }
        await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume()
            }
        }
        // Let any MainActor delivery tasks scheduled by the serial queue run.
        await Task.yield()
    }

    private func scheduleSyncCheck(delay: Bool) {
        guard sessionActive, foregroundState == .active, let bridge else { return }
        activationTask?.cancel()
        activationTask = nil
        if delay && activationSettleDelay > .zero {
            let generation = sessionGeneration
            let settle = activationSettleDelay
            activationTask = Task { @MainActor [weak self] in
                do { try await Task.sleep(for: settle) } catch { return }
                guard let self, !Task.isCancelled, self.sessionActive,
                      self.foregroundState == .active, self.sessionGeneration == generation else { return }
                self.performSyncCheck(using: bridge)
            }
        } else {
            performSyncCheck(using: bridge)
        }
    }

    private func writeRemoteText(_ text: String, using bridge: PasteboardBridge) {
        let state = queueState
        queue.async {
            let newCount = bridge.writeString(text)
            state.suppressedChangeCount = newCount
            state.lastObservedChangeCount = newCount
        }
    }

    private func performSyncCheck(using bridge: PasteboardBridge) {
        guard sessionActive, foregroundState == .active, !localReadInFlight else { return }
        let generation = sessionGeneration
        let epoch = remoteEpoch
        let deferredRemote = pendingRemoteText
        pendingRemoteText = nil
        localReadInFlight = true
        let state = queueState

        queue.async { [weak self] in
            let currentCount = bridge.changeCount

            func applyDeferredRemoteIfNeeded() {
                if let deferredRemote {
                    let newCount = bridge.writeString(deferredRemote)
                    state.suppressedChangeCount = newCount
                    state.lastObservedChangeCount = newCount
                }
            }

            func finish(_ text: String?) {
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    self.localReadInFlight = false
                    if let text,
                       self.sessionActive,
                       self.sessionGeneration == generation,
                       self.remoteEpoch == epoch {
                        self.onLocalText(text, generation)
                    } else if self.pendingRemoteText != nil,
                              self.sessionActive,
                              self.foregroundState == .active,
                              let bridge = self.bridge {
                        self.performSyncCheck(using: bridge)
                    }
                }
            }

            // 1. Nothing changed locally since our last sync or remote write.
            if let observed = state.lastObservedChangeCount, currentCount == observed {
                applyDeferredRemoteIfNeeded()
                finish(nil)
                return
            }

            // 2. This changeCount was produced by our own remote write.
            if let suppressed = state.suppressedChangeCount, currentCount == suppressed {
                state.lastObservedChangeCount = currentCount
                applyDeferredRemoteIfNeeded()
                finish(nil)
                return
            }

            // 3. User already declined reading this exact changeCount.
            if let declined = state.lastDeclinedChangeCount, currentCount == declined {
                state.lastObservedChangeCount = currentCount
                applyDeferredRemoteIfNeeded()
                finish(nil)
                return
            }

            // 4. Local pasteboard changed (or initial sync for a fresh session).
            // Record `changeCount` immediately so this item is never re-checked.
            state.lastObservedChangeCount = currentCount

            // Metadata-only check: never triggers the iOS "Allow Paste" prompt.
            guard bridge.hasStrings else {
                applyDeferredRemoteIfNeeded()
                finish(nil)
                return
            }

            // Programmatic read runs off MainActor so video never stalls if iOS prompts.
            let text = bridge.readString()
            let countAfterRead = bridge.changeCount

            guard let text else {
                if countAfterRead == currentCount {
                    state.lastDeclinedChangeCount = currentCount
                }
                applyDeferredRemoteIfNeeded()
                finish(nil)
                return
            }

            state.lastDeclinedChangeCount = nil
            if countAfterRead != currentCount {
                state.lastObservedChangeCount = countAfterRead
            }

            let validText = (!text.isEmpty && text.utf8.count <= Self.maxClipboardBytes) ? text : nil
            if validText == nil {
                applyDeferredRemoteIfNeeded()
            }
            finish(validText)
        }
    }
}
