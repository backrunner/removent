import SwiftUI
import Network

enum RemoteNetworkProfile: String, Equatable {
    case normal
    case cellular
    case constrained

    static func classify(isConstrained: Bool, isExpensive: Bool, isCellular: Bool) -> RemoteNetworkProfile {
        if isConstrained { return .constrained }
        if isCellular || isExpensive { return .cellular }
        return .normal
    }
}

@MainActor
extension ControllerModel {
    func startNetworkMonitor() {
        guard pathMonitor == nil else { return }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let profile = RemoteNetworkProfile.classify(
                isConstrained: path.isConstrained,
                isExpensive: path.isExpensive,
                isCellular: path.usesInterfaceType(.cellular)
            )
            Task { @MainActor [weak self] in
                self?.updateNetworkProfile(profile)
            }
        }
        monitor.start(queue: DispatchQueue(label: "com.alkinum.removent.network-path", qos: .utility))
        pathMonitor = monitor
    }

    func updateNetworkProfile(_ profile: RemoteNetworkProfile, force: Bool = false) {
        guard force || profile != networkProfile else { return }
        networkProfile = profile
        _ = try? call(["op": "set_network_profile", "profile": profile.rawValue])
    }

    func handleScenePhase(_ phase: ScenePhase) {
        switch phase {
        case .background:
            clipboardSync.handleScenePhase(.background)
            background()
        case .inactive:
            clipboardSync.handleScenePhase(.inactive)
            if isBackgrounded {
                foreground(isActive: false)
            } else if ready && !recovering {
                pollEventsOnly()
            }
        case .active:
            foreground(isActive: true)
            clipboardSync.handleScenePhase(.active)
        @unknown default:
            break
        }
    }

    func background() {
        clipboardSync.updateForegroundState(.backgroundOrReturning)
        guard !isBackgrounded else { return }
        isBackgrounded = true
        servicesStarted = false
        discovery.stop()
        displayLink?.isPaused = true
        UIApplication.shared.isIdleTimerDisabled = false
        let activeSession = presentingSession && (ready || recovering || isConnecting)
        let waitingForPrompt = presentingSession && (needsPIN || certificatePrompt != nil)
        wasActiveBeforeBackground = activeSession
        if activeSession {
            audio.stop()
            if supportsMediaPause {
                // Pause video/audio encoding on the host so background keepalive
                // uses virtually zero data while keeping the session live for instant return.
                _ = try? call(["op": "set_media_paused", "generation": generation, "paused": true])
                beginBackgroundKeepAlive()
            } else if networkProfile != .normal {
                // On cellular / Low Data Mode with a host that cannot pause media,
                // suspend immediately to avoid burning mobile data; foreground auto-resumes.
                suspendForBackground()
            } else {
                beginBackgroundKeepAlive()
            }
        } else if waitingForPrompt {
            beginBackgroundKeepAlive()
        }
    }

    func foreground(isActive: Bool = true) {
        let returningFromBackground = isBackgrounded
        isBackgrounded = false
        endBackgroundKeepAlive()
        cloudSync?.wake()
        servicesStarted = true
        displayLink?.isPaused = false
        #if DEBUG
        if !ProcessInfo.processInfo.arguments.contains("--ui-testing") { startDiscovery() }
        #else
        startDiscovery()
        #endif
        defer {
            if isActive {
                clipboardSync.updateForegroundState(.active)
            }
        }
        guard returningFromBackground else { return }
        pollEventsOnly()
        guard presentingSession else {
            wasActiveBeforeBackground = false
            suspendedInBackground = false
            return
        }
        if suspendedInBackground {
            suspendedInBackground = false
            wasActiveBeforeBackground = false
            resumeSeamless()
            return
        }
        if ready && !recovering {
            wasActiveBeforeBackground = false
            UIApplication.shared.isIdleTimerDisabled = true
            if supportsMediaPause {
                _ = try? call(["op": "set_media_paused", "generation": generation, "paused": false])
            }
            if canRefresh {
                _ = try? call(["op": "foreground_probe", "generation": generation])
            }
            updateNetworkProfile(networkProfile, force: true)
            if remoteAudio {
                startAudioIfNeeded(rate: audioSampleRate, channels: audioChannels)
            }
            return
        }
        if wasActiveBeforeBackground && !isConnecting && !recovering && !needsPIN && certificatePrompt == nil {
            wasActiveBeforeBackground = false
            resumeSeamless()
        }
    }

    func suspendForBackground() {
        clipboardSync.sessionDidPause()
        if let result = try? call(["op": "suspend"]) as? [String: Any],
           let value = result["generation"] as? NSNumber {
            generation = value.uint64Value
            suspendedInBackground = (result["resumable"] as? Bool) ?? (retryCommand != nil)
        } else {
            suspendedInBackground = retryCommand != nil
        }
        audio.stop()
    }

    func handleBackgroundExpiration() {
        defer { endBackgroundKeepAlive() }
        guard isBackgrounded, presentingSession else { return }
        if ready || recovering || isConnecting {
            suspendForBackground()
        }
    }

    func beginBackgroundKeepAlive() {
        endBackgroundKeepAlive()
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "RemoventSessionKeepAlive") { [weak self] in
            Task { @MainActor [weak self] in
                self?.handleBackgroundExpiration()
            }
        }
    }

    func endBackgroundKeepAlive() {
        guard backgroundTask != .invalid else { return }
        let task = backgroundTask
        backgroundTask = .invalid
        UIApplication.shared.endBackgroundTask(task)
    }

    func scheduleReconnectBanner() {
        reconnectBannerTask?.cancel()
        reconnectingBanner = false
        reconnectBannerTask = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .milliseconds(450)) } catch { return }
            guard let self, !Task.isCancelled, self.recovering, self.ready else { return }
            self.reconnectingBanner = true
        }
    }

    func cancelReconnectBanner() {
        reconnectBannerTask?.cancel()
        reconnectBannerTask = nil
        reconnectingBanner = false
    }

    func resumeSeamless() {
        clipboardSync.sessionDidPause()
        let preserveCanvas = ready && frameSize != .zero
        if let result = try? call(["op": "resume"]) as? [String: Any],
           let value = result["generation"] as? NSNumber {
            generation = value.uint64Value
            error = nil
            recovering = true
            networkOverlay = false
            networkOffline = false
            needsPIN = false
            certificatePrompt = nil
            isConnecting = !preserveCanvas
            status = L("Reconnecting…", "正在重新连接…")
            if preserveCanvas { scheduleReconnectBanner() }
            return
        }
        guard let retryCommand else { return }
        if preserveCanvas {
            do {
                guard let result = try call(retryCommand) as? [String: Any],
                      let value = result["generation"] as? NSNumber else {
                    throw MobileError.message("Controller returned an invalid session")
                }
                generation = value.uint64Value
                error = nil
                recovering = true
                networkOverlay = false
                networkOffline = false
                needsPIN = false
                certificatePrompt = nil
                isConnecting = false
                status = L("Reconnecting…", "正在重新连接…")
                scheduleReconnectBanner()
            } catch {
                self.error = error.localizedDescription
                disconnect(dismiss: false)
            }
        } else {
            retry()
        }
    }
}
