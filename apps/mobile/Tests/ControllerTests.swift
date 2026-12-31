import XCTest
import GameController
@testable import RemoventMobile

@MainActor
final class ControllerTests: XCTestCase {
    func testComputerReportsDriveOnlyTheIncomingIOSController() async throws {
        let input = GamepadInput()
        defer { input.stop() }
        var reports = [PadState?]()
        input.send = { reports.append($0) }
        input.setConfiguration(.init(session: UUID(), route: .native, mirror: true))
        input.receive(PadState(buttons: 8192, rt: 191, lx: 16000))
        for _ in 0..<100 {
            if input.incoming?.controller?.extendedGamepad?.buttonB.isPressed == true {break}
            try await Task.sleep(for: .milliseconds(20))
        }
        let profile = try XCTUnwrap(input.incoming?.controller?.extendedGamepad)
        XCTAssertTrue(profile.buttonB.isPressed)
        XCTAssertEqual(profile.rightTrigger.value, 191.0 / 255, accuracy: 0.02)
        XCTAssertEqual(profile.leftThumbstick.xAxis.value, 16000.0 / 32767, accuracy: 0.02)
        input.receive(PadState())
        for _ in 0..<50 where profile.buttonB.isPressed {try await Task.sleep(for: .milliseconds(10))}
        XCTAssertFalse(profile.buttonB.isPressed)
        input.receive(nil)
        XCTAssertNil(input.incoming)
        XCTAssertEqual(reports, [PadState()])
    }

    func testGamepadMergesPhoneAndTouchButNeverComputerReports() async throws {
        let input = GamepadInput()
        var reports = [PadState?]()
        var subscriptions = [Bool]()
        input.send = { reports.append($0) }
        input.watch = { subscriptions.append($0) }
        let id = UUID()
        input.setConfiguration(.init(session: id, route: .native, mirror: true))
        let controller = GCController.withExtendedGamepad()
        let profile = try XCTUnwrap(controller.extendedGamepad)
        profile.buttonA.setValue(1)
        profile.leftThumbstick.setValueForXAxis(0.5, yAxis: -1)
        profile.rightTrigger.setValue(0.5)
        input.bind(controller)
        let held = PadState(buttons: 4096, rt: 128, lx: 16384, ly: -32767)
        XCTAssertEqual(input.sent, held)
        let count = reports.count
        input.receive(PadState(buttons: 8192))
        XCTAssertEqual(reports.count, count)
        input.updateTouch(PadState(buttons: 0x4000, lt: 255))
        XCTAssertEqual(input.sent, PadState(buttons: 0x5000, lt: 255, rt: 128, lx: 16384, ly: -32767))
        input.bind(nil)
        XCTAssertEqual(input.sent, PadState(buttons: 0x4000, lt: 255))
        input.updateTouch(PadState())
        XCTAssertEqual(input.sent, PadState())
        input.setConfiguration(.init(session: id, route: .monitor, mirror: true))
        XCTAssertNil(reports.last!)
        let ended = reports.count
        input.receive(held)
        input.updateTouch(held)
        input.stop()
        XCTAssertNil(input.mirrored)
        XCTAssertEqual(reports.count, ended)
        XCTAssertEqual(subscriptions, [true, false, true, false])
    }

    func testGamepadStopsPendingMotionAndReleasesSharedMappedKeys() async throws {
        let input = GamepadInput()
        var reports = [PadState?]()
        var keys = [Int]()
        input.send = { reports.append($0) }
        input.key = { code, down in keys.append(down ? code : -code) }
        let id = UUID()
        input.setConfiguration(.init(session: id, route: .native, mirror: false))
        input.updateTouch(PadState(lx: 20))
        input.updateTouch(PadState(lx: 300))
        input.updateTouch(PadState(lx: 350))
        input.setConfiguration(.init(session: id, route: .keys, mirror: false))
        let ended = reports.count
        input.updateTouch(PadState(buttons: 1))
        input.updateTouch(PadState(buttons: 1, ry: 18000))
        input.updateTouch(PadState(ry: 18000))
        XCTAssertEqual(keys, [126])
        input.updateTouch(PadState(ly: 17000))
        input.stop()
        input.stop()
        try await Task.sleep(for: .milliseconds(20))
        XCTAssertEqual(keys, [126, -126, 13, -13])
        XCTAssertEqual(ended, reports.count)
        XCTAssertNil(reports.last!)
    }

    func testGamepadLayoutKeepsTargetsSeparateAcrossRotations() {
        for (w,h) in [(320,480), (370,700), (682,266), (720,306), (1000,650), (722,920), (550,402)] {
            let size = CGSize(width:w, height:h)
            for swapped in [false,true] {
                let layout = PadControl.layout(in: size, swapped: swapped)
                XCTAssertEqual(layout.count, 18)
                for (control, frame) in layout {
                    XCTAssertTrue(CGRect(origin:.zero, size:size).insetBy(dx:-0.01,dy:-0.01).contains(frame))
                    for (other, target) in layout where other != control {
                        XCTAssertFalse(frame.insetBy(dx:0.01,dy:0.01).intersects(target),
                                       "\(control) overlaps \(other) in \(size)")
                    }
                }
            }
        }
    }

    func testRemoteAudioFollowsSoundAndReleasesOnMuteOrSilence() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        func activity(_ active: Bool) {
            model.accept(["generation": 0, "type": "audio_activity", "active": active])
        }
        func waitForPlayback() async throws {
            for _ in 0..<200 {
                if model.audio.running || model.error != nil { break }
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTAssertNil(model.error)
            XCTAssertTrue(model.audio.running)
        }
        model.presentingSession = true
        model.accept(["generation": 0, "type": "ready", "audio": true])
        await Task.yield()
        XCTAssertFalse(model.audio.starting || model.audio.running)
        activity(true)
        try await waitForPlayback()
        model.muted = true
        XCTAssertFalse(model.audio.starting || model.audio.running)
        activity(false)
        model.muted = false
        await Task.yield()
        XCTAssertFalse(model.audio.starting || model.audio.running)
        activity(true)
        try await waitForPlayback()
        activity(false)
        XCTAssertFalse(model.audio.starting || model.audio.running)
        activity(true)
        try await waitForPlayback()
        model.background()
        XCTAssertFalse(model.audio.starting || model.audio.running)
        activity(false)
        model.foreground()
        await Task.yield()
        XCTAssertFalse(model.audio.starting || model.audio.running)
    }

    func testActionAndSecondaryTextContrastInBothAppearances() {
        func luminance(_ color: UIColor, traits: UITraitCollection) -> CGFloat {
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            XCTAssertTrue(color.resolvedColor(with: traits).getRed(&r, green: &g, blue: &b, alpha: &a))
            func linear(_ channel: CGFloat) -> CGFloat {
                channel <= 0.04045 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
        }
        for appearance in [UIUserInterfaceStyle.light, .dark] {
            for contrast in [UIAccessibilityContrast.normal, .high] {
                let traits = UITraitCollection {
                    $0.userInterfaceStyle = appearance
                    $0.accessibilityContrast = contrast
                }
                func check(_ foreground: UIColor, on background: UIColor) {
                    let text = luminance(foreground, traits: traits)
                    let surface = luminance(background, traits: traits)
                    XCTAssertGreaterThanOrEqual((max(text, surface) + 0.05) / (min(text, surface) + 0.05), 4.5)
                }
                check(.white, on: UIColor(resource: .mobilePrimaryAction))
                for background in [UIColor.systemGroupedBackground, .secondarySystemGroupedBackground] {
                    check(UIColor(resource: .mobileSecondaryText), on: background)
                    check(UIColor(resource: .mobileLink), on: background)
                }
            }
        }
    }

    func testNativeCredentialEditingAndScopeNeverEnterConnectionPayload() throws {
        var credential = NativeCredential(host:Array(repeating:1, count:32), mode:"system_account",
            value:#"{"username":"owner","password":"old"}"#, remember:true)
        XCTAssertEqual(credential.username, "owner")
        credential.password = "new"; credential.username = "other"
        XCTAssertEqual(credential.password, "new"); XCTAssertEqual(credential.username, "other")
        var draft = ConnectionDraft(); draft.host = "mac.local"; draft.nativeCredentials = [credential]
        let scope = draft.nativeCredentialScope
        draft.videoQuality = .ultra
        XCTAssertEqual(draft.nativeCredentialScope, scope)
        let data = try JSONSerialization.data(withJSONObject:draft.request(audio:true, clipboard:true))
        let text = String(decoding:data, as:UTF8.self)
        XCTAssertFalse(text.contains("other")); XCTAssertFalse(text.contains("new"))
        draft.port = "48689"
        XCTAssertNotEqual(draft.nativeCredentialScope, scope)
    }

    func testSavedNativeAuthenticationFailureProvidesEditingRecovery() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory:directory, startServices:false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at:directory) }
        model.accept(["type":"closed", "generation":0, "error":"pairing failed: saved_native_credentials_failed"])
        XCTAssertEqual(model.error, L("Saved credentials were rejected. Edit the connection to update them.", "已保存的凭据未通过验证，请编辑连接以更新凭据。"))
        XCTAssertTrue(model.savedCredentialsRejected)
        XCTAssertFalse(model.needsPIN)
    }

    func testBonjourUsesSharedLocalAddressFilterAndKeepsRemoteAliases() {
        for address in ["127.0.0.1", "127.42.0.1", "::1", "::ffff:127.0.0.1", "0.0.0.0", "::"] {
            XCTAssertNil(BonjourDiscovery.remoteHost([address]))
        }
        XCTAssertEqual(BonjourDiscovery.remoteHost(["127.0.0.1", "198.51.100.11", "::1"]), "198.51.100.11")
        XCTAssertEqual(BonjourDiscovery.remoteHost(["2001:db8::11"]), "2001:db8::11")
        XCTAssertNil(BonjourDiscovery.remoteHost(["localhost", "mac-studio.local."]))
        var interfaces: UnsafeMutablePointer<ifaddrs>?
        XCTAssertEqual(getifaddrs(&interfaces), 0)
        defer { freeifaddrs(interfaces) }
        var current = interfaces
        var checked = 0
        while let node = current {
            defer { current = node.pointee.ifa_next }
            guard let address = node.pointee.ifa_addr,
                  [AF_INET, AF_INET6].contains(Int32(address.pointee.sa_family)) else { continue }
            var host = [CChar](repeating:0, count:Int(NI_MAXHOST))
            if getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                XCTAssertNil(BonjourDiscovery.remoteHost([String(cString:host)]))
                checked += 1
            }
        }
        XCTAssertGreaterThan(checked, 0)
    }

    func testNearbyDeduplicationUsesProtocolPortAndBroadcastAliases() throws {
        var bookmark = try JSONDecoder().decode(Bookmark.self, from: Data(#"{"id":"office","name":"br-gateway","protocol":"vnc","host":"192.168.1.11","port":5900,"username":"","domain":"","accept_invalid_certificate":false,"relay":null,"credentials_review_required":false,"password_hint":false}"#.utf8))
        let device = NearbyDevice(id:"discovered", name:"Mac mini", host:"192.168.1.11", port:5900, protocol:.vnc,
            advertisedHosts:["mac-mini.local.", "2001:db8::1", "fe80::1%8"])
        XCTAssertTrue(NearbyDevice.visible([device], excluding:[bookmark]).isEmpty)
        XCTAssertEqual(NearbyDevice.visible([device, device], excluding:[]).count, 1)
        bookmark.port = 5901
        XCTAssertEqual(NearbyDevice.visible([device], excluding:[bookmark]).count, 1)
        bookmark.port = 5900; bookmark.protocol = .rdp
        XCTAssertEqual(NearbyDevice.visible([device], excluding:[bookmark]).count, 1)
        bookmark.protocol = .vnc; bookmark.host = "MAC-MINI.LOCAL."
        XCTAssertTrue(bookmark.matches(device))
        bookmark.host = "[2001:0db8::1]"
        XCTAssertTrue(bookmark.matches(device))
        bookmark.host = "fe80::1%9"
        XCTAssertFalse(bookmark.matches(device))
        bookmark.host = "fe80:0:0:0:0:0:0:1%8"
        XCTAssertTrue(bookmark.matches(device))
        bookmark.relay = RelayRoute(endpoint:"removent://relay.example:443", transport:"websocket", server_fingerprint:"", host_fingerprint:"")
        XCTAssertFalse(bookmark.matches(device))
    }

    func testNetworkRecoveryPreservesCanvasAndOnlyShowsOverlayForSystemOutage() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        model.accept(["type":"ready", "generation":0, "codec":"VNC"])
        model.frameSize = CGSize(width: 2560, height: 1440)
        model.accept(["type":"recovery", "generation":0, "offline":false, "visible":false])
        XCTAssertTrue(model.ready); XCTAssertTrue(model.recovering)
        XCTAssertFalse(model.networkOverlay); XCTAssertNil(model.error)
        model.accept(["type":"recovery", "generation":0, "offline":true, "visible":true])
        XCTAssertTrue(model.ready); XCTAssertTrue(model.networkOverlay); XCTAssertTrue(model.networkOffline)
        XCTAssertEqual(model.frameSize, CGSize(width: 2560, height: 1440))
        model.accept(["type":"recovery", "generation":0, "offline":false, "visible":true])
        XCTAssertTrue(model.networkOverlay); XCTAssertFalse(model.networkOffline)
        model.accept(["type":"ready", "generation":0, "codec":"VNC"])
        XCTAssertFalse(model.recovering); XCTAssertFalse(model.networkOverlay)
        model.accept(["type":"closed", "generation":0, "error":"retry limit"])
        XCTAssertFalse(model.ready); XCTAssertEqual(model.error, "retry limit")
        model.disconnect(dismiss: false)
        model.accept(["type":"recovery", "generation":0, "offline":true, "visible":true])
        XCTAssertFalse(model.networkOverlay)
    }

    func testCloudImportKeepsCredentialsLocalAndSeparatesAccounts() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        func sync(_ command: [String: Any]) throws { try model.call(["op": "sync", "command": command]) }
        try sync(["op": "enable", "enabled": true])
        try sync(["op": "bind", "scope": "test/account-A"])
        let record: [String: Any] = ["id": String(repeating: "a", count: 32), "system_fields": NSNull(), "payload": [
            "version": 1, "revision": String(repeating: "b", count: 32), "data": [
                "name": "Cloud computer", "protocol": "vnc", "host": "test.invalid", "port": 5900,
                "username": "", "domain": "", "relay": NSNull()]]]
        try sync(["op": "apply", "scope": "test/account-A", "records": [record]])
        try model.reload()
        let bookmark = try XCTUnwrap(model.bookmarks.first)
        XCTAssertEqual(bookmark.title, "Cloud computer")
        XCTAssertEqual(bookmark.credentials_review_required, true)
        XCTAssertTrue(ConnectionDraft(bookmark).requiresCredentialReview)
        XCTAssertFalse(bookmark.password_hint)
        XCTAssertFalse(bookmark.accept_invalid_certificate)
        XCTAssertNil(ConnectionDraft(bookmark).credentialID)
        try sync(["op": "bind", "scope": "test/account-B"])
        try model.reload(); XCTAssertTrue(model.bookmarks.isEmpty)
        XCTAssertThrowsError(try sync(["op": "apply", "scope": "test/account-A", "records": [record]]))
        try sync(["op": "bind", "scope": "test/account-A"])
        try model.reload(); XCTAssertEqual(model.bookmarks.first?.id, bookmark.id)
    }

    func testConnectionCodeValidationDoesNotRequireHiddenPortOrHostPin() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft(); draft.host = "123456-654321"; draft.port = "invalid"
        XCTAssertTrue(draft.isPairingCode)
        try model.validate(draft)
        XCTAssertThrowsError(try model.save(draft), "A one-time credential must never be saved or synced")
        draft.useRelay = true; draft.relayEndpoint = "removent://relay.example:443"
        try model.validate(draft)
        draft.host = "office"
        try model.validate(draft)
    }

    func testCertificateConfirmationIgnoresStaleEventsAndClearsOnDisconnect() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        model.accept(["type":"certificate", "generation":99, "destination":"stale", "relay":true])
        XCTAssertNil(model.certificateDestination)
        model.accept(["type":"certificate", "generation":0, "destination":"office", "relay":false])
        XCTAssertEqual(model.certificateDestination, "office")
        XCTAssertFalse(model.confirmingRelay); XCTAssertFalse(model.isConnecting)
        model.disconnect(dismiss:false)
        XCTAssertNil(model.certificateDestination)
        model.accept(["type":"certificate", "generation":0, "destination":"stale", "relay":true])
        XCTAssertNil(model.certificateDestination)
    }

    func testDismissedRelayPromptCannotAnswerTheNextComputerPrompt() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        model.accept(["type":"certificate", "generation":0, "destination":"relay", "relay":true])
        let relayID = model.certificatePrompt!.id
        model.accept(["type":"certificate", "generation":0, "destination":"computer", "relay":false])
        let computerID = model.certificatePrompt!.id
        model.confirmCertificate(false, promptID:relayID)
        XCTAssertEqual(model.certificatePrompt?.id, computerID)
        XCTAssertEqual(model.certificateDestination, "computer")
        XCTAssertNil(model.error)
    }

    func testZoomedCoordinatesAndEdges() {
        XCTAssertEqual(CanvasView.remotePoint(CGPoint(x:150,y:100), imageSize:CGSize(width:300,height:200),
            remoteSize:CGSize(width:1920,height:1080)), CGPoint(x:960,y:540))
        XCTAssertEqual(CanvasView.remotePoint(CGPoint(x:900,y:-10), imageSize:CGSize(width:300,height:200),
            remoteSize:CGSize(width:1920,height:1080)), CGPoint(x:1919,y:0))
        XCTAssertNil(CanvasView.remotePoint(.zero,imageSize:.zero,remoteSize:.zero))
    }
    func testRelayUsesWireTransportAndNoCertificateBypass() throws {
        var draft = ConnectionDraft(); draft.host = "office"; draft.useRelay = true
        draft.relayEndpoint = "removent://relay.example:443"; draft.hostFingerprint = String(repeating:"a",count:64)
        let request = try draft.request(audio:true,clipboard:true)
        XCTAssertEqual((request["relay"] as? [String:Any])?["transport"] as? String, "websocket")
        XCTAssertEqual(request["accept_invalid_certificate"] as? Bool, false)
    }
    func testRelaySNIAndOptionalCertificateValidation() throws {
        var draft = ConnectionDraft(); draft.host = "office"; draft.useRelay = true
        draft.relayEndpoint = "removent://127.0.0.1:443"
        var route = try XCTUnwrap(try draft.request(audio: false, clipboard: false)["relay"] as? [String: Any])
        XCTAssertEqual(route["accept_invalid_certificate"] as? Bool, false)
        XCTAssertEqual(route["host_fingerprint"] as? String, "")
        draft.relayServerName = "relay.example"; draft.verifyRelayCertificate = false
        route = try XCTUnwrap(try draft.request(audio: false, clipboard: false)["relay"] as? [String: Any])
        XCTAssertEqual(route["server_name"] as? String, "relay.example")
        XCTAssertEqual(route["accept_invalid_certificate"] as? Bool, true)
        let legacy = try JSONDecoder().decode(RelayRoute.self, from: Data(#"{"endpoint":"removent://relay.example:443","transport":"websocket","server_fingerprint":"","host_fingerprint":""}"#.utf8))
        XCTAssertNil(legacy.accept_invalid_certificate)
        XCTAssertNil(legacy.server_name)
    }

    func testKeyboardModifiersAndSpecialKeys() {
        XCTAssertEqual(RemoteKeyboard.modifiers([.command,.shift]),18)
        XCTAssertEqual(RemoteKeyboard.special(.keyboardLeftArrow),123)
        XCTAssertEqual(RemoteKeyboard.macKey(for:"c"),8)
    }

    func testVideoQualitySurvivesSaveEditAndReloadPerConnection() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        for quality in VideoQuality.allCases {
            var draft = ConnectionDraft()
            draft.host = "\(quality.rawValue).test.invalid"
            draft.videoQuality = quality
            try model.save(draft)
        }
        try model.reload()
        XCTAssertEqual(model.bookmarks.count, 4)
        for bookmark in model.bookmarks {
            let quality = try XCTUnwrap(bookmark.video_quality)
            var edit = ConnectionDraft(bookmark)
            XCTAssertEqual(edit.videoQuality, quality)
            edit.name = "Renamed"
            try model.save(edit)
            XCTAssertEqual(try edit.request(audio: false, clipboard: false)["video_quality"] as? String, quality.rawValue)
        }
        try model.reload()
        XCTAssertEqual(Set(model.bookmarks.compactMap { $0.video_quality }), Set(VideoQuality.allCases))
    }

    func testDraftValidationAndSavedPasswordIntent() throws {
        var draft = ConnectionDraft()
        draft.host = "  \n"
        XCTAssertThrowsError(try draft.request(audio: false, clipboard: false))
        draft.host = "  mac.local \n"; draft.port = " 5900 "
        XCTAssertEqual(try draft.request(audio: false, clipboard: false)["host"] as? String, "mac.local")
        draft.port = "65536"
        XCTAssertThrowsError(try draft.request(audio: false, clipboard: false))
        draft.protocol = .rdp; draft.port = "3389"
        XCTAssertThrowsError(try draft.request(audio: false, clipboard: false))
        draft.username = "tester"; draft.useRelay = true
        XCTAssertThrowsError(try draft.request(audio: false, clipboard: false))
    }

    func testEditingNamePreservesKeychainPasswordAndRejectsAnotherHost() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer {
            for bookmark in model.bookmarks { XCTAssertNoThrow(try model.delete(bookmark)) }
            try? FileManager.default.removeItem(at: directory)
        }
        XCTAssertNil(model.error)
        var draft = ConnectionDraft(); draft.protocol = .vnc; draft.host = "test.invalid"
        draft.port = "5900"; draft.password = "synthetic-review-password"
        try model.save(draft)
        var edit = ConnectionDraft(try XCTUnwrap(model.bookmarks.first))
        XCTAssertTrue(edit.hasSavedPassword)
        XCTAssertNotNil(edit.credentialID)
        edit.name = "Renamed computer"
        try model.save(edit)
        XCTAssertTrue(try XCTUnwrap(model.bookmarks.first).password_hint)
        try model.validate(edit)
        edit.host = "another.invalid"
        XCTAssertThrowsError(try model.validate(edit)) { error in
            XCTAssertEqual(ConnectionIssue.from(error, draft: edit).field, .password)
        }
        XCTAssertThrowsError(try model.save(edit))
        XCTAssertEqual(model.bookmarks.first?.host, "test.invalid")
        edit.host = "test.invalid"; edit.replaceSavedPassword = true
        XCTAssertNil(edit.credentialID)
        try model.save(edit)
        XCTAssertFalse(try XCTUnwrap(model.bookmarks.first).password_hint)
    }

    func testAuthenticationPromptFollowsHostPolicyAndIgnoresStaleEvents() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        model.accept(["type": "pin", "generation": 0, "mode": "password"])
        XCTAssertTrue(model.needsPIN); XCTAssertEqual(model.authenticationMode, "password")
        model.accept(["type": "pin", "generation": 99, "mode": "otp"])
        XCTAssertEqual(model.authenticationMode, "password")
        model.accept(["type": "pin", "generation": 0, "mode": "otp"])
        XCTAssertEqual(model.authenticationMode, "otp")
        model.accept(["type": "ready", "generation": 0])
        XCTAssertFalse(model.needsPIN)
    }

    func testSessionFailureAndIndependentRefreshCapability() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        model.accept(["type": "progress", "generation": 0, "stage": "NewStageWithoutEllipsis"])
        XCTAssertTrue(model.isConnecting)
        model.accept(["type": "pin", "generation": 0])
        XCTAssertTrue(model.needsPIN); XCTAssertFalse(model.isConnecting)
        model.accept(["type": "ready", "generation": 0, "clipboard": false, "refresh": true])
        XCTAssertTrue(model.ready); XCTAssertTrue(model.canRefresh); XCTAssertFalse(model.remoteClipboard)
        model.onFrame = { _ in }
        model.input(["kind": "key", "code": 53, "modifiers": 0, "down": true])
        XCTAssertFalse(model.ready); XCTAssertFalse(model.isConnecting)
        XCTAssertEqual(model.status, L("Disconnected", "连接已断开"))
        XCTAssertNotNil(model.error)
        XCTAssertNotNil(model.onFrame, "The canvas must stay subscribed for reconnect")
    }

    func testNativeSystemKeyboardInputAndUnicodeForwarding() {
        let keyboard = RemoteKeyboard()
        var deletions = 0
        var text: [String] = []
        var keys: [Int] = []
        keyboard.backspace = { deletions += 1 }
        keyboard.sendText = { text.append($0) }
        keyboard.sendKey = { code, _, down in if down { keys.append(code) } }
        XCTAssertNil(keyboard.inputView, "Session keyboard must use the native iOS system keyboard")
        XCTAssertEqual(keyboard.autocorrectionType, .no)
        XCTAssertEqual(keyboard.autocapitalizationType, .none)
        XCTAssertEqual(keyboard.smartQuotesType, .no)
        XCTAssertEqual(keyboard.smartDashesType, .no)
        XCTAssertEqual(keyboard.keyboardAppearance, .dark)

        keyboard.insertText("ni")
        XCTAssertEqual(text, ["n", "i"], "Each ASCII letter must be sent immediately")
        keyboard.insertText("中文é🙂")
        XCTAssertEqual(text, ["n", "i", "中文é🙂"], "Committed Unicode/IME text must be forwarded")
        keyboard.insertText(" A1!\n\t")
        XCTAssertEqual(text, ["n", "i", "中文é🙂", " ", "A", "1", "!"])
        keyboard.deleteBackward()
        XCTAssertEqual(deletions, 1)
        XCTAssertEqual(keys, [36, 48])
    }

    func testFunctionKeysF1ThroughF12MapToMacVirtualKeycodes() {
        let expected: [(String, Int, UIKeyboardHIDUsage)] = [
            ("F1", 122, .keyboardF1), ("F2", 120, .keyboardF2), ("F3", 99, .keyboardF3),
            ("F4", 118, .keyboardF4), ("F5", 96, .keyboardF5), ("F6", 97, .keyboardF6),
            ("F7", 98, .keyboardF7), ("F8", 100, .keyboardF8), ("F9", 101, .keyboardF9),
            ("F10", 109, .keyboardF10), ("F11", 103, .keyboardF11), ("F12", 111, .keyboardF12),
        ]
        XCTAssertEqual(SessionView.functionKeys.count, 12)
        for (index, item) in expected.enumerated() {
            XCTAssertEqual(SessionView.functionKeys[index].title, item.0)
            XCTAssertEqual(SessionView.functionKeys[index].code, item.1)
            XCTAssertEqual(RemoteKeyboard.special(item.2), item.1)
        }
    }

    func testHardwareKeyboardUsesEnglishPhysicalKeys() {
        XCTAssertEqual(RemoteKeyboard.englishCharacter(.keyboardA, modifiers: []), "a")
        XCTAssertEqual(RemoteKeyboard.englishCharacter(.keyboardA, modifiers: [.shift]), "A")
        XCTAssertEqual(RemoteKeyboard.englishCharacter(.keyboardA, modifiers: [.alphaShift]), "A")
        XCTAssertEqual(RemoteKeyboard.englishCharacter(.keyboardA, modifiers: [.alphaShift, .shift]), "a")
        XCTAssertEqual(RemoteKeyboard.englishCharacter(.keyboard1, modifiers: [.shift]), "!")
        XCTAssertNil(RemoteKeyboard.englishCharacter(.keyboardEscape, modifiers: []))
    }

    func testShiftedEnglishShortcutsKeepTheirPhysicalKeyAndShift() throws {
        for (character, code) in [("A", 0), ("!", 18), ("?", 44), (":", 41), ("{", 33), ("~", 50)] {
            let key = try XCTUnwrap(RemoteKeyboard.macKeyStroke(for: character.unicodeScalars.first!))
            XCTAssertEqual(key.code, code)
            XCTAssertEqual(key.modifiers, 2, "Ctrl/Option + \(character) must retain Shift")
        }
        XCTAssertEqual(RemoteKeyboard.macKeyStroke(for: "a")?.modifiers, 0)
        for value in 32...126 {
            XCTAssertNotNil(RemoteKeyboard.macKeyStroke(for: Unicode.Scalar(value)!), "Every printable ASCII key must support shortcuts")
        }
        XCTAssertNil(RemoteKeyboard.macKeyStroke(for: "中"))
    }

    func testLandscapeViewportUsesCurrentWindowAcrossKeyboardAndResize() {
        let original = CGSize(width: 874, height: 402)
        XCTAssertEqual(SessionView.viewportSize(available: CGSize(width: 874, height: 382), window: original, ready: true), original)
        let resized = CGSize(width: 874, height: 350)
        XCTAssertEqual(SessionView.viewportSize(available: CGSize(width: 874, height: 330), window: resized, ready: true), resized)
        let portrait = CGSize(width: 402, height: 874)
        let portraitWithKeyboard = CGSize(width: 402, height: 614)
        XCTAssertEqual(SessionView.viewportSize(available: portraitWithKeyboard, window: portrait, ready: true), portrait)
        XCTAssertEqual(SessionView.viewportSize(available: portrait, window: original, ready: true), portrait, "Do not use a stale window orientation")
        XCTAssertEqual(SessionView.viewportSize(available: .zero, window: original, ready: false), CGSize(width: 1, height: 1))
        XCTAssertEqual(SessionView.viewportSize(available: CGSize(width: CGFloat.nan, height: -20), window: .zero, ready: false), CGSize(width: 1, height: 1))
    }

    func testRemoteFocusHonorsManualKeyboardOverridesAndValidatesBounds() throws {
        let focus = try XCTUnwrap(RemoteTextFocus(bounds: [1024, 16384, 60000, 65535]))
        guard case .active(let rect) = focus else { return XCTFail("Expected a field") }
        XCTAssertEqual(rect.minY, 0.25, accuracy: 0.0001)
        XCTAssertEqual(rect.maxY, 1, accuracy: 0.0001)
        XCTAssertEqual(RemoteTextFocus(bounds: NSNull()), .inactive)
        XCTAssertNil(RemoteTextFocus(bounds: nil))
        XCTAssertNil(RemoteTextFocus(bounds: [10, 10, 0, 30]))
        XCTAssertNil(RemoteTextFocus(bounds: [0, 1, 65536, 100]))
        XCTAssertNil(RemoteTextFocus(bounds: [0, 1, 2]))
        var keyboard = SessionKeyboard.hidden
        keyboard.focusChanged(focus)
        XCTAssertEqual(keyboard, .automatic)
        keyboard.userDismissed()
        keyboard.focusChanged(focus)
        XCTAssertFalse(keyboard.visible)
        keyboard.selectedTarget()
        keyboard.focusChanged(focus)
        XCTAssertTrue(keyboard.visible)
        keyboard.focusChanged(.inactive)
        XCTAssertFalse(keyboard.visible)
        keyboard = .manual
        keyboard.focusChanged(focus)
        keyboard.focusChanged(.inactive)
        XCTAssertEqual(keyboard, .manual)
    }

    func testTextFocusIsScopedToTheConnectedAttempt() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var updates: [RemoteTextFocus] = []
        model.onTextFocus = { updates.append($0) }
        let event: [String: Any] = ["generation": 0, "type": "text_input_focus", "bounds": [0, 0, 100, 80]]
        model.accept(["generation": 0, "type": "ready"])
        model.accept(event)
        XCTAssertTrue(updates.isEmpty)
        model.accept(["generation": 0, "type": "ready", "supports_text_focus": true])
        let first = try XCTUnwrap(model.textFocusSession)
        model.accept(event)
        model.accept(["generation": 1, "type": "text_input_focus", "bounds": NSNull()])
        model.accept(["generation": 0, "type": "recovery"])
        model.accept(event)
        XCTAssertEqual(updates.count, 1)
        model.accept(["generation": 0, "type": "ready", "supports_text_focus": true])
        XCTAssertNotEqual(model.textFocusSession, first)
        model.accept(["generation": 0, "type": "text_input_focus", "bounds": NSNull()])
        XCTAssertEqual(updates.last, .inactive)
        XCTAssertEqual(updates.count, 2)
    }

    func testKeyboardAndViewportPreferencesAreIndependent() {
        for state in [SessionKeyboard.hidden, .dismissed, .manual, .automatic] {
            XCTAssertFalse(state.needsTextFocus(automatic: false, keepVisible: false))
            XCTAssertEqual(state.needsTextFocus(automatic: false, keepVisible: true), state.visible)
            XCTAssertTrue(state.needsTextFocus(automatic: true, keepVisible: false))
            XCTAssertTrue(state.needsTextFocus(automatic: true, keepVisible: true))
            var afterChange = state
            afterChange.automaticChanged()
            XCTAssertEqual(afterChange, state == .manual ? .manual : .hidden)
        }
    }

    func testDelayedBlurCannotHideKeyboardAfterRefocusOrSessionChange() async throws {
        let canvas = CanvasView()
        canvas.setConnected(true)
        canvas.focusSubscription = UUID()
        var changes: [RemoteTextFocus] = []
        canvas.onTextFocus = { changes.append($0) }
        let field = RemoteTextFocus.active(CGRect(x: 0.2, y: 0.7, width: 0.5, height: 0.1))
        canvas.applyTextFocus(.inactive)
        canvas.applyTextFocus(field)
        canvas.applyTextFocus(.inactive)
        canvas.focusSubscription = UUID()
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(changes, [field])
        canvas.applyTextFocus(.inactive)
        canvas.focusSubscription = nil
        canvas.applyTextFocus(field)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(changes, [field])
    }

    func testTypingFollowsFocusAtFixedViewportWithoutLosingZoomOrPan() throws {
        let canvas = CanvasView(frame: CGRect(x: 0, y: 0, width: 840, height: 390))
        let scroll = try XCTUnwrap(canvas.subviews.compactMap { $0 as? UIScrollView }.first)
        let picture = try XCTUnwrap(canvas.viewForZooming(in: scroll))
        let frame = try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 160, height: 90)).image { _ in }.cgImage)
        canvas.setConnected(true)
        canvas.layoutIfNeeded()
        canvas.show(frame)
        canvas.focusSubscription = UUID()
        scroll.setZoomScale(2, animated: false)
        scroll.contentOffset = CGPoint(x: 110, y: 95)
        let original = picture.convert(picture.bounds, to: canvas)
        let viewport = CGRect(x: 34, y: 10, width: 752, height: 104)
        canvas.selectTarget(CGPoint(x: 0.4, y: 0.8))
        canvas.typingViewport = viewport
        canvas.layoutIfNeeded()
        let image = picture.bounds
        for y in [0.03, 0.88, 0.42] {
            let rect = CGRect(x: 0.57, y: y, width: 0.18, height: 0.065)
            canvas.applyTextFocus(.active(rect))
            canvas.layoutIfNeeded()
            let field = picture.convert(rect.applying(CGAffineTransform(scaleX: image.width, y: image.height)), to: canvas)
            XCTAssertTrue(viewport.insetBy(dx: -1, dy: -1).contains(field), "Field should remain above shortcuts")
            XCTAssertEqual(scroll.zoomScale, 2)
        }
        canvas.typingViewport = nil
        canvas.layoutIfNeeded()
        let restored = picture.convert(picture.bounds, to: canvas)
        XCTAssertEqual(restored.minX, original.minX, accuracy: 1)
        XCTAssertEqual(restored.minY, original.minY, accuracy: 1)
        XCTAssertEqual(scroll.zoomScale, 2)
    }

    func testLateFocusReplacesOnlyTheAutomaticOverview() throws {
        let canvas = CanvasView(frame: CGRect(x: 0, y: 0, width: 820, height: 380))
        let scroll = try XCTUnwrap(canvas.subviews.compactMap { $0 as? UIScrollView }.first)
        let picture = try XCTUnwrap(canvas.viewForZooming(in: scroll))
        let frame = try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 160, height: 90)).image { _ in }.cgImage)
        canvas.setConnected(true)
        canvas.layoutIfNeeded()
        canvas.show(frame)
        let original = picture.frame.height
        let viewport = CGRect(x: 0, y: 0, width: 820, height: 130)
        canvas.focusSubscription = UUID()
        canvas.typingViewport = viewport
        canvas.layoutIfNeeded()
        XCTAssertEqual(picture.frame.height, viewport.height, accuracy: 1)
        let field = RemoteTextFocus.active(CGRect(x: 0.3, y: 0.8, width: 0.4, height: 0.1))
        canvas.applyTextFocus(field)
        canvas.layoutIfNeeded()
        XCTAssertEqual(picture.frame.height, original, accuracy: 1)
        canvas.fitRequest += 1
        canvas.applyTextFocus(field)
        canvas.layoutIfNeeded()
        XCTAssertEqual(picture.frame.height, viewport.height, accuracy: 1)
    }

    func testTypingViewportSurvivesLiveWindowResize() throws {
        let canvas = CanvasView()
        let scroll = try XCTUnwrap(canvas.subviews.compactMap { $0 as? UIScrollView }.first)
        let picture = try XCTUnwrap(canvas.viewForZooming(in: scroll))
        let frame = try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 160, height: 90)).image { _ in }.cgImage)
        canvas.setConnected(true)
        canvas.show(frame)
        // Exercise compact outer, expanded inner and narrow shared windows on
        // the same UIKit view, including asymmetric insets next to side controls.
        let sizes = [CGSize(width: 466, height: 678), CGSize(width: 890, height: 626),
                     CGSize(width: 340, height: 626), CGSize(width: 466, height: 678)]
        for (index, size) in sizes.enumerated() {
            canvas.frame = CGRect(origin: .zero, size: size)
            let viewport = CGRect(x: 8, y: 12, width: size.width - 54, height: size.height * 0.48)
            canvas.typingViewport = viewport
            canvas.setNeedsLayout()
            canvas.layoutIfNeeded()
            XCTAssertEqual(scroll.frame, viewport)
            if index == 0 {
                let desktop = picture.convert(picture.bounds, to: canvas)
                XCTAssertTrue(viewport.insetBy(dx: -1, dy: -1).contains(desktop),
                              "With no click, an already-focused field could be anywhere on the desktop")
            } else {
                XCTAssertEqual(scroll.zoomScale, 2, "Resizing an open keyboard must preserve manual zoom")
            }
            let middle = picture.convert(CGPoint(x: picture.bounds.midX, y: picture.bounds.midY), to: canvas)
            XCTAssertEqual(middle.x, viewport.midX, accuracy: 1)
            XCTAssertEqual(middle.y, viewport.midY, accuracy: 1)
            scroll.setZoomScale(2, animated: false)
        }
        XCTAssertEqual(scroll.zoomScale, 2)
        canvas.typingViewport = nil
        canvas.layoutIfNeeded()
        XCTAssertEqual(scroll.frame, canvas.bounds)
        XCTAssertEqual(scroll.zoomScale, 1, "Restore the full-size fitted desktop after the typing overview")
    }

    func testFloatingKeyboardLeavesAnUnobstructedTypingArea() {
        let area = CGRect(x: 12, y: 20, width: 820, height: 500)
        for keyboard in [CGRect(x: 580, y: 70, width: 260, height: 280),
                         CGRect(x: 20, y: 330, width: 350, height: 180)] {
            let visible = SessionView.uncoveredArea(in: area, avoiding: keyboard)
            XCTAssertTrue(area.contains(visible))
            XCTAssertTrue(visible.intersection(keyboard).isEmpty)
            XCTAssertGreaterThan(visible.height, 200)
        }
    }

    func testNativeKeyboardReturnAndEditingChangedForwardCommittedText() {
        let receiver = RemoteKeyboard()
        var text: [String] = []
        var keys: [Int] = []
        receiver.sendText = { text.append($0) }
        receiver.sendKey = { code, _, down in if down { keys.append(code) } }
        receiver.text = "hello"
        receiver.sendActions(for: .editingChanged)
        XCTAssertEqual(text, ["h", "e", "l", "l", "o"])
        XCTAssertEqual(receiver.text, "")
        XCTAssertFalse(receiver.textFieldShouldReturn(receiver))
        XCTAssertEqual(keys, [36])
    }

    func testDesktopFitsBothOrientationsAndTabletWindows() {
        let remote = CGSize(width: 1920, height: 1080)
        for viewport in [CGSize(width: 852, height: 393), CGSize(width: 393, height: 852),
                         CGSize(width: 510, height: 420)] {
            let fit = CanvasView.displaySize(remoteSize: remote, viewport: viewport)
            XCTAssertLessThanOrEqual(fit.width, viewport.width)
            XCTAssertLessThanOrEqual(fit.height, viewport.height)
            XCTAssertTrue(fit.width == viewport.width || fit.height == viewport.height)
            XCTAssertEqual(fit.width / fit.height, remote.width / remote.height, accuracy: 0.001)
        }
    }

    func testBackgroundKeepAliveKeepsSessionReadyAndForegroundResumesSeamlessly() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        model.presentingSession = true
        model.accept(["type": "ready", "generation": 0, "codec": "Hevc", "refresh": true, "host_os": "macos"])
        model.frameSize = CGSize(width: 1920, height: 1080)
        XCTAssertTrue(model.ready)
        XCTAssertEqual(model.hostOS, .macOS)

        model.background()
        XCTAssertTrue(model.isBackgrounded)
        XCTAssertTrue(model.ready, "Short backgrounding must keep the active session alive")
        XCTAssertEqual(model.frameSize, CGSize(width: 1920, height: 1080))

        model.foreground()
        XCTAssertFalse(model.isBackgrounded)
        XCTAssertTrue(model.ready)
        XCTAssertFalse(model.recovering)
    }

    func testBackgroundExpirationSuspendsAndForegroundAutoResumesPreservingCanvas() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        var draft = ConnectionDraft()
        draft.protocol = .vnc
        draft.host = "127.0.0.1"
        draft.port = "5999"
        try model.connect(draft)
        model.ready = true
        model.isConnecting = false
        model.frameSize = CGSize(width: 2560, height: 1440)

        model.background()
        XCTAssertTrue(model.isBackgrounded)
        model.handleBackgroundExpiration()
        XCTAssertTrue(model.ready, "Canvas state stays intact while suspended in background")
        XCTAssertEqual(model.frameSize, CGSize(width: 2560, height: 1440))

        model.foreground()
        XCTAssertFalse(model.isBackgrounded)
        XCTAssertTrue(model.recovering, "Returning to foreground must automatically start seamless recovery")
        XCTAssertTrue(model.ready, "Last desktop frame stays visible during seamless recovery")
        XCTAssertEqual(model.frameSize, CGSize(width: 2560, height: 1440))
    }

    func testBackgroundDropAutomaticallyReconnectsOnForeground() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        var draft = ConnectionDraft()
        draft.protocol = .vnc
        draft.host = "127.0.0.1"
        draft.port = "5999"
        // Establish the previous session without racing queued live VNC progress
        // events against the simulated close. Foreground still starts a real retry.
        model.retryCommand = ["op": "connect", "request": try draft.request(audio: false, clipboard: false)]
        model.presentingSession = true
        model.accept(["type": "ready", "generation": 0, "codec": "VNC"])

        model.background()
        model.accept(["type": "closed", "generation": 0, "error": "Connection interrupted"])
        XCTAssertEqual(model.error, "Connection interrupted")

        model.foreground()
        XCTAssertGreaterThan(model.generation, 0)
        XCTAssertTrue(model.isConnecting, "A session dropped in background must reconnect automatically on foreground")
        XCTAssertNil(model.error)
    }

    func testPerOSNativeCursorsAndDynamicRemoteCursorBitmaps() throws {
        XCTAssertEqual(RemoteHostOS.resolve("macos", codec: "Hevc", isMobileHost: false), .macOS)
        XCTAssertEqual(RemoteHostOS.resolve("windows", codec: "Hevc", isMobileHost: false), .windows)
        XCTAssertEqual(RemoteHostOS.resolve("linux", codec: "VNC", isMobileHost: false), .linux)
        XCTAssertEqual(RemoteHostOS.resolve("android", codec: "Hevc", isMobileHost: true), .android)
        XCTAssertEqual(RemoteHostOS.resolve(nil, codec: "RDP", isMobileHost: false), .windows)
        XCTAssertEqual(RemoteHostOS.resolve(nil, codec: "Hevc", isMobileHost: true), .android)
        XCTAssertEqual(RemoteHostOS.resolve(nil, codec: "Hevc", isMobileHost: false), .macOS)

        // Render each OS default cursor and confirm valid geometry, exact tip alignment,
        // and OS-distinct fill color.
        func sampleRGBA(_ appearance: RemoteCursorAppearance, atPoint pt: CGPoint) -> (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) {
            guard let cg = appearance.image.cgImage else { return (-1, -1, -1, -1) }
            let scale = appearance.image.scale
            let px = min(max(0, Int(round(pt.x * scale))), cg.width - 1)
            let py = min(max(0, Int(round(pt.y * scale))), cg.height - 1)
            var rgba = [UInt8](repeating: 0, count: 4)
            let ctx = CGContext(data: &rgba, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            ctx.draw(cg, in: CGRect(x: -px, y: -(cg.height - 1 - py), width: cg.width, height: cg.height))
            return (CGFloat(rgba[0]) / 255.0, CGFloat(rgba[1]) / 255.0, CGFloat(rgba[2]) / 255.0, CGFloat(rgba[3]) / 255.0)
        }
        func sampleLuminance(_ appearance: RemoteCursorAppearance, atPoint pt: CGPoint) -> CGFloat {
            let s = sampleRGBA(appearance, atPoint: pt)
            return 0.299 * s.r + 0.587 * s.g + 0.114 * s.b
        }
        func makeCursorBitmap(width: Int, height: Int, glyphWidth: Int, glyphHeight: Int) -> Data {
            var rgba = Data(repeating: 0, count: width * height * 4)
            rgba.withUnsafeMutableBytes { raw in
                guard let bytes = raw.bindMemory(to: UInt8.self).baseAddress else { return }
                for y in 0..<min(height, glyphHeight) {
                    for x in 0..<min(width, glyphWidth) {
                        let offset = (y * width + x) * 4
                        bytes[offset] = 255
                        bytes[offset + 1] = 255
                        bytes[offset + 2] = 255
                        bytes[offset + 3] = 255
                    }
                }
            }
            return rgba
        }

        let macCursor = RemoteCursorRenderer.defaultCursor(for: .macOS)
        let winCursor = RemoteCursorRenderer.defaultCursor(for: .windows)
        let linuxCursor = RemoteCursorRenderer.defaultCursor(for: .linux)
        let androidCursor = RemoteCursorRenderer.defaultCursor(for: .android)
        for cursor in [macCursor, winCursor, linuxCursor, androidCursor] {
            XCTAssertGreaterThanOrEqual(cursor.image.scale, 4)
            XCTAssertEqual(cursor.image.size, cursor.size)
            XCTAssertGreaterThan(cursor.size.width, 16)
            XCTAssertLessThanOrEqual(cursor.size.width, 22)
            XCTAssertGreaterThan(cursor.size.height, 16)
            XCTAssertLessThanOrEqual(cursor.size.height, 26)
            XCTAssertGreaterThan(cursor.hotspot.x, 0)
            XCTAssertGreaterThan(cursor.hotspot.y, 0)
            XCTAssertLessThan(cursor.hotspot.x, cursor.size.width / 2)
            XCTAssertLessThan(cursor.hotspot.y, cursor.size.height / 2)
            // Outer tip must sit right at hotspot without an oversized miter shooting above it.
            let aboveTip = sampleRGBA(cursor, atPoint: CGPoint(x: cursor.hotspot.x, y: cursor.hotspot.y - 1.5))
            XCTAssertLessThan(aboveTip.a, 0.25, "Cursor tip must not protrude above hotspot")
            let atTip = sampleRGBA(cursor, atPoint: CGPoint(x: cursor.hotspot.x + 0.6, y: cursor.hotspot.y + 1.0))
            XCTAssertGreaterThan(atTip.a, 0.5, "Cursor tip must be visible at hotspot")
        }
        // Sample inside the arrow body (offset from top-left tip hotspot):
        // macOS arrow interior is black; Windows Aero arrow interior is white.
        let bodySample = CGPoint(x: macCursor.hotspot.x + 2.5, y: macCursor.hotspot.y + 8.0)
        XCTAssertLessThan(sampleLuminance(macCursor, atPoint: bodySample), 0.15, "macOS pointer interior must be black")
        XCTAssertGreaterThan(sampleLuminance(winCursor, atPoint: bodySample), 0.85, "Windows pointer interior must be white")

        // Verify dynamic RGBA cursor bitmap scaling across 100%, 150%, and 200% DPI slots.
        let dpi100 = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 32, height: 32, hotspotX: 4, hotspotY: 6,
            rgba: makeCursorBitmap(width: 32, height: 32, glyphWidth: 12, glyphHeight: 19)
        ))
        XCTAssertEqual(dpi100.size, CGSize(width: 32, height: 32))
        XCTAssertEqual(dpi100.hotspot, CGPoint(x: 4, y: 6))

        let dpi150 = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 48, height: 48, hotspotX: 6, hotspotY: 9,
            rgba: makeCursorBitmap(width: 48, height: 48, glyphWidth: 18, glyphHeight: 28)
        ))
        XCTAssertEqual(dpi150.size.width, 32, accuracy: 0.01)
        XCTAssertEqual(dpi150.size.height, 32, accuracy: 0.01)
        XCTAssertEqual(dpi150.hotspot.x, 4, accuracy: 0.01)
        XCTAssertEqual(dpi150.hotspot.y, 6, accuracy: 0.01)

        let dpi200 = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 64, height: 64, hotspotX: 8, hotspotY: 12,
            rgba: makeCursorBitmap(width: 64, height: 64, glyphWidth: 24, glyphHeight: 38)
        ))
        XCTAssertEqual(dpi200.size, CGSize(width: 32, height: 32))
        XCTAssertEqual(dpi200.hotspot, CGPoint(x: 4, y: 6))

        // Tightly-cropped 2x Retina bitmaps (e.g. 24x34 macOS VNC) normalize their visible glyph
        // down to standard desktop pointer scale instead of rendering 2x oversized.
        let retinaCropped = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 24, height: 34, hotspotX: 0, hotspotY: 0,
            rgba: Data(repeating: 255, count: 24 * 34 * 4)
        ))
        XCTAssertEqual(retinaCropped.size.height, 20, accuracy: 0.1)
        XCTAssertLessThan(retinaCropped.size.width, 16)

        // Small 1x cursors keep their natural size without upscaling.
        let tiny = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 16, height: 16, hotspotX: 8, hotspotY: 8,
            rgba: makeCursorBitmap(width: 16, height: 16, glyphWidth: 12, glyphHeight: 12)
        ))
        XCTAssertEqual(tiny.size, CGSize(width: 16, height: 16))
        XCTAssertEqual(tiny.hotspot, CGPoint(x: 8, y: 8))

        // Verify viewport-proportional cursor display scaling across phones, tablets, and zoom.
        XCTAssertEqual(CanvasView.cursorDisplayScale(imageSize: .zero), 1.0)
        let phonePortraitScale = CanvasView.cursorDisplayScale(imageSize: CGSize(width: 402, height: 226))
        let phoneLandscapeScale = CanvasView.cursorDisplayScale(imageSize: CGSize(width: 715, height: 402))
        let portraitHostScale = CanvasView.cursorDisplayScale(imageSize: CGSize(width: 402, height: 715))
        let tabletScale = CanvasView.cursorDisplayScale(imageSize: CGSize(width: 1180, height: 664))
        let zoomedScale = CanvasView.cursorDisplayScale(imageSize: CGSize(width: 2860, height: 1608))
        XCTAssertEqual(phonePortraitScale, 0.58, accuracy: 0.01)
        XCTAssertGreaterThan(phoneLandscapeScale, phonePortraitScale)
        XCTAssertLessThan(phoneLandscapeScale, 0.75)
        XCTAssertEqual(portraitHostScale, phoneLandscapeScale, accuracy: 0.001)
        XCTAssertEqual(tabletScale, 1.0, accuracy: 0.001)
        XCTAssertEqual(zoomedScale, 1.0, accuracy: 0.001)

        // Verify CanvasView switches OS cursor, scales it to the rendered phone viewport,
        // keeps the hotspot centered, and applies dynamic bitmap/default updates.
        let canvas = CanvasView(frame: CGRect(x: 0, y: 0, width: 402, height: 874))
        let remoteFrame = try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 1920, height: 1080)).image { _ in }.cgImage)
        canvas.touchMode = .trackpad
        canvas.setConnected(true)
        canvas.show(remoteFrame)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.renderedCursorFrame.width, macCursor.size.width * phonePortraitScale, accuracy: 0.2)
        XCTAssertEqual(canvas.renderedCursorFrame.height, macCursor.size.height * phonePortraitScale, accuracy: 0.2)
        XCTAssertEqual(canvas.renderedCursorFrame.minX + macCursor.hotspot.x * phonePortraitScale, 201, accuracy: 1)
        XCTAssertEqual(canvas.renderedCursorFrame.minY + macCursor.hotspot.y * phonePortraitScale, 437, accuracy: 1)

        canvas.hostOS = .windows
        XCTAssertGreaterThan(sampleLuminance(canvas.cursorAppearance, atPoint: bodySample), 0.85)
        canvas.applyCursor(.bitmap(width: 16, height: 16, hotspotX: 8, hotspotY: 8, rgba: makeCursorBitmap(width: 16, height: 16, glyphWidth: 12, glyphHeight: 12)))
        XCTAssertEqual(canvas.cursorAppearance.hotspot, CGPoint(x: 8, y: 8))
        canvas.applyCursor(.default)
        XCTAssertEqual(canvas.cursorAppearance.hotspot, winCursor.hotspot)
    }

    func testCellularBackgroundWithoutMediaPauseSuspendsToSaveDataAndResumesOnForeground() throws {
        XCTAssertEqual(RemoteNetworkProfile.classify(isConstrained: true, isExpensive: false, isCellular: false), .constrained)
        XCTAssertEqual(RemoteNetworkProfile.classify(isConstrained: false, isExpensive: true, isCellular: false), .cellular)
        XCTAssertEqual(RemoteNetworkProfile.classify(isConstrained: false, isExpensive: false, isCellular: true), .cellular)
        XCTAssertEqual(RemoteNetworkProfile.classify(isConstrained: false, isExpensive: false, isCellular: false), .normal)

        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        var draft = ConnectionDraft()
        draft.protocol = .rdp
        draft.host = "127.0.0.1"
        draft.port = "3389"
        draft.username = "user"
        try model.connect(draft)
        model.ready = true
        model.isConnecting = false
        model.supportsMediaPause = false
        model.frameSize = CGSize(width: 1920, height: 1080)
        model.updateNetworkProfile(.cellular)
        XCTAssertEqual(model.networkProfile, .cellular)

        // Legacy/RDP host without media pause on cellular must suspend immediately
        // instead of burning cellular data in background, while preserving canvas.
        model.background()
        XCTAssertTrue(model.ready, "Last frame remains intact while suspended")

        model.foreground()
        XCTAssertTrue(model.recovering, "Foreground automatically resumes suspended cellular session")
        XCTAssertTrue(model.ready)
    }

    func testBackgroundWithMediaPauseKeepsCellularSessionAliveWithoutDataWaste() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        model.presentingSession = true
        model.accept([
            "type": "ready", "generation": 0, "codec": "Hevc",
            "refresh": true, "supports_media_pause": true, "host_os": "macos",
        ])
        model.updateNetworkProfile(.cellular)
        XCTAssertTrue(model.supportsMediaPause)

        model.background()
        XCTAssertTrue(model.ready, "Session with MediaPause stays live (with host stream paused)")
        model.foreground()
        XCTAssertTrue(model.ready)
        XCTAssertFalse(model.recovering)
    }

    func testTwoFingerScrollLocksAndNeverHijacksIntoZoom() {
        final class Token {}
        let tokens = [Token(), Token()]
        let f1 = ObjectIdentifier(tokens[0]), f2 = ObjectIdentifier(tokens[1])
        defer { _ = tokens }
        var arbiter = RemoteTouchArbiter()

        // Start two fingers 50pt apart while already zoomed in at 2.0x (both zoom-in & zoom-out allowed).
        XCTAssertTrue(arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 200)),
                     TouchPointSample(id: f2, location: CGPoint(x: 150, y: 200))],
            at: 0
        ).isEmpty)

        // Slide both fingers downward together while naturally widening by 6pt.
        let lockActions = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 97, y: 184)),
                     TouchPointSample(id: f2, location: CGPoint(x: 153, y: 184))],
            at: 0.03, zoomScale: 2.0
        )
        XCTAssertEqual(arbiter.phase, .twoScroll)
        XCTAssertTrue(lockActions.contains { if case .scrollBegan = $0 { return true }; return false })
        XCTAssertFalse(lockActions.contains { if case .zoomBegan = $0 { return true }; return false })

        // Even if finger spacing drifts significantly mid-scroll, zoom must NOT hijack.
        let midActions = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 75, y: 150)),
                     TouchPointSample(id: f2, location: CGPoint(x: 175, y: 150))],
            at: 0.08, zoomScale: 2.0
        )
        XCTAssertEqual(arbiter.phase, .twoScroll)
        XCTAssertTrue(midActions.contains { if case .scrollChanged = $0 { return true }; return false })
        XCTAssertFalse(midActions.contains { if case .zoomBegan = $0 { return true }; return false })

        // Lifting one finger slightly early ends scroll and absorbs remaining lift without cursor movement.
        let liftOne = arbiter.touchesEnded(
            remaining: [TouchPointSample(id: f1, location: CGPoint(x: 75, y: 150))],
            at: 0.12
        )
        XCTAssertEqual(liftOne, [.scrollEnded])
        XCTAssertEqual(arbiter.phase, .absorbingLift)
        XCTAssertTrue(arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 95, y: 165))],
            at: 0.14, zoomScale: 2.0
        ).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 0.16).isEmpty)
        XCTAssertEqual(arbiter.phase, .idle)
    }

    func testPinchToZoomNeverLeaksScrollEvents() {
        final class Token {}
        let tokens = [Token(), Token()]
        let f1 = ObjectIdentifier(tokens[0]), f2 = ObjectIdentifier(tokens[1])
        defer { _ = tokens }
        var arbiter = RemoteTouchArbiter()

        // Symmetric spread at 1.0x
        _ = arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 170, y: 300)),
                     TouchPointSample(id: f2, location: CGPoint(x: 230, y: 300))],
            at: 0
        )
        let spread = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 155, y: 300)),
                     TouchPointSample(id: f2, location: CGPoint(x: 245, y: 300))],
            at: 0.04, zoomScale: 1.0
        )
        XCTAssertEqual(arbiter.phase, .twoZoom)
        XCTAssertTrue(spread.contains { if case .zoomBegan = $0 { return true }; return false })
        XCTAssertTrue(spread.contains { if case let .zoomChanged(scale, _) = $0 { return scale > 1.0 }; return false })
        XCTAssertFalse(spread.contains { if case .scrollBegan = $0 { return true }; return false })
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 0.10), [.zoomEnded])

        // Thumb-anchored pinch-out from 2.0x (one finger stationary, other pulls inward)
        _ = arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 300)),
                     TouchPointSample(id: f2, location: CGPoint(x: 200, y: 300))],
            at: 1.0
        )
        let pinchOut = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 300)),
                     TouchPointSample(id: f2, location: CGPoint(x: 170, y: 300))],
            at: 1.05, zoomScale: 2.0
        )
        XCTAssertEqual(arbiter.phase, .twoZoom)
        XCTAssertTrue(pinchOut.contains { if case let .zoomChanged(scale, _) = $0 { return scale < 1.0 }; return false })
        XCTAssertFalse(pinchOut.contains { if case .scrollBegan = $0 { return true }; return false })
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 1.10), [.zoomEnded])
    }

    func testAnchoredPinchAtEachLimitStaysLocalUntilLift() {
        let fingers = [NSObject(), NSObject()]
        func points(_ x: CGFloat) -> [TouchPointSample] {
            [TouchPointSample(id: ObjectIdentifier(fingers[0]), location: CGPoint(x: 100, y: 100)),
             TouchPointSample(id: ObjectIdentifier(fingers[1]), location: CGPoint(x: x, y: 100))]
        }
        for (limit, direction): (CGFloat, CGFloat) in [(1, -1), (4, 1)] {
            var arbiter = RemoteTouchArbiter()
            _ = arbiter.touchesBegan(active: points(200), at: 0)
            for step in 1...6 {
                let actions = arbiter.touchesMoved(active: points(200 + direction * CGFloat(step * 5)),
                                                   at: Double(step) / 120, zoomScale: limit)
                XCTAssertFalse(actions.contains { if case .scrollBegan = $0 { return true }; return false })
            }
            XCTAssertEqual(arbiter.phase, .twoZoom)
            XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 0.1), [.zoomEnded])
        }
    }

    func testTwoFingerTapRequiresTheSameTwoRestingFingers() {
        let fingers = [NSObject(), NSObject(), NSObject()]
        func finger(_ id: Int, _ x: CGFloat) -> TouchPointSample {
            TouchPointSample(id: ObjectIdentifier(fingers[id]), location: CGPoint(x: x, y: 100))
        }
        let start = [finger(0, 40), finger(1, 80)]
        var arbiter = RemoteTouchArbiter()
        for replacement in [false, true] {
            _ = arbiter.touchesBegan(active: start, at: 0)
            _ = arbiter.touchesEnded(remaining: [start[0]], at: 0.05)
            if replacement {
                _ = arbiter.touchesBegan(active: [start[0], finger(2, 80)], at: 0.09)
            } else {
                _ = arbiter.touchesMoved(active: [finger(0, 75)], at: 0.09, zoomScale: 1)
            }
            XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 0.13).isEmpty)
        }
        _ = arbiter.touchesBegan(active: start, at: 1)
        _ = arbiter.touchesEnded(remaining: [start[0]], at: 1.05)
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 1.08), [.rightTap(location: CGPoint(x: 60, y: 100))])
    }

    func testNativeTouchModeFitsTheFullScreenAndUsesOnlyTheVisibleViewport() throws {
        let canvas = CanvasView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let scroll = try XCTUnwrap(canvas.subviews.compactMap { $0 as? UIScrollView }.first)
        let overlay = try XCTUnwrap(canvas.subviews.compactMap { $0 as? NativeTouchOverlay }.first)
        let picture = try XCTUnwrap(canvas.viewForZooming(in: scroll))
        canvas.setConnected(true)
        canvas.layoutIfNeeded()
        canvas.show(try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 160, height: 90)).image { _ in }.cgImage))
        scroll.setZoomScale(3, animated: false)
        canvas.touchMode = .nativeTouch
        XCTAssertEqual(scroll.zoomScale, 1)
        XCTAssertFalse(overlay.isHidden)
        canvas.typingViewport = CGRect(x: 12, y: 36, width: 366, height: 310)
        canvas.layoutIfNeeded()
        XCTAssertEqual(overlay.frame, canvas.typingViewport)
        XCTAssertTrue(overlay.bounds.insetBy(dx: -1, dy: -1).contains(picture.convert(picture.bounds, to: overlay)))
        canvas.setInputAllowed(false)
        XCTAssertFalse(overlay.isUserInteractionEnabled)
        canvas.setInputAllowed(true)
        canvas.touchMode = .direct
        XCTAssertTrue(overlay.isHidden)
    }

    func testStaggeredTwoFingerAndThreeFingerHandoffsAvoidCursorConflicts() {
        final class Token {}
        let tokens = [Token(), Token(), Token()]
        let f1 = ObjectIdentifier(tokens[0]), f2 = ObjectIdentifier(tokens[1]), f3 = ObjectIdentifier(tokens[2])
        defer { _ = tokens }
        var arbiter = RemoteTouchArbiter()

        // Staggered 2-finger landing: finger 1 nudges 10pt in 40ms before finger 2 lands -> revert nudge!
        _ = arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 200))], at: 0)
        let nudge = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 110, y: 200))],
            at: 0.03, zoomScale: 1.0
        )
        XCTAssertTrue(nudge.contains(.cursorPanBegan))
        let handoff = arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 110, y: 200)),
                     TouchPointSample(id: f2, location: CGPoint(x: 160, y: 200))],
            at: 0.05
        )
        XCTAssertEqual(handoff, [.cursorPanReverted])
        XCTAssertEqual(arbiter.phase, .twoUndecided)

        // Finger 3 lands -> clean transition to 3-finger viewport pan with zero scroll/zoom leak.
        XCTAssertTrue(arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 110, y: 200)),
                     TouchPointSample(id: f2, location: CGPoint(x: 160, y: 200)),
                     TouchPointSample(id: f3, location: CGPoint(x: 210, y: 200))],
            at: 0.07
        ).isEmpty)
        XCTAssertEqual(arbiter.phase, .threePan)
        let pan = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 130, y: 210)),
                     TouchPointSample(id: f2, location: CGPoint(x: 180, y: 210)),
                     TouchPointSample(id: f3, location: CGPoint(x: 230, y: 210))],
            at: 0.10, zoomScale: 2.0
        )
        XCTAssertEqual(pan, [.viewportPanChanged(delta: CGPoint(x: 20, y: 10))])
        XCTAssertEqual(
            arbiter.touchesEnded(remaining: [TouchPointSample(id: f1, location: CGPoint(x: 130, y: 210))], at: 0.12),
            [.viewportPanEnded]
        )
        XCTAssertEqual(arbiter.phase, .absorbingLift)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 0.14).isEmpty)

        // Deliberate 1-finger cursor glide followed by dropping 2nd finger preserves cursor and scrolls.
        _ = arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 100))], at: 2.0)
        _ = arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: CGPoint(x: 140, y: 100))], at: 2.2, zoomScale: 1.0)
        let keepCursor = arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 140, y: 100)),
                     TouchPointSample(id: f2, location: CGPoint(x: 190, y: 100))],
            at: 2.25
        )
        XCTAssertEqual(keepCursor, [.cursorPanEnded])
        XCTAssertEqual(arbiter.phase, .twoUndecided)

        // Slight inward squeeze at zoomScale 1.0 while sliding still scrolls cleanly.
        let scrollAtMinZoom = arbiter.touchesMoved(
            active: [TouchPointSample(id: f1, location: CGPoint(x: 144, y: 118)),
                     TouchPointSample(id: f2, location: CGPoint(x: 186, y: 118))],
            at: 2.30, zoomScale: 1.0
        )
        XCTAssertEqual(arbiter.phase, .twoScroll)
        XCTAssertTrue(scrollAtMinZoom.contains { if case .scrollBegan = $0 { return true }; return false })
    }

    func testSingleClickDragSupportsJitterImmunityTapDragAndFingerHandoff() {
        final class Token {}
        let tokens = [Token(), Token()]
        let f1 = ObjectIdentifier(tokens[0]), f2 = ObjectIdentifier(tokens[1])
        defer { _ = tokens }

        // 1. 120Hz micro-jitter stays undecided even after >16pt cumulative travel, and long-press anchors at singleStart.
        var arbiter = RemoteTouchArbiter()
        arbiter.allowsTapDrag = true
        arbiter.allowsDragHandoff = true
        let start = CGPoint(x: 100, y: 200)
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: start)], at: 0).isEmpty)
        for i in 1...12 {
            let jitter = CGPoint(x: start.x + (i.isMultiple(of: 2) ? 2.0 : -1.5), y: start.y + (i.isMultiple(of: 2) ? -1.0 : 1.0))
            XCTAssertTrue(arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: jitter)], at: Double(i) * 0.015, zoomScale: 1.0).isEmpty)
            XCTAssertEqual(arbiter.phase, .singleUndecided)
        }
        XCTAssertEqual(arbiter.longPressFired(), [.dragBegan(location: start)])
        XCTAssertEqual(arbiter.phase, .singleDrag)
        // First move computes delta from latest resting point (zero jump) and skips zero-delta updates.
        let resting = CGPoint(x: start.x + 2.0, y: start.y - 1.0)
        XCTAssertTrue(arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: resting)], at: 0.25, zoomScale: 1.0).isEmpty)
        XCTAssertEqual(
            arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: CGPoint(x: resting.x + 12, y: resting.y + 4))], at: 0.27, zoomScale: 1.0),
            [.dragChanged(delta: CGPoint(x: 12, y: 4), location: CGPoint(x: resting.x + 12, y: resting.y + 4))]
        )

        // 2. Trackpad 2-finger drag assist, no 2x speed spike when both slide, and seamless finger relay handoff.
        let f1Hold = CGPoint(x: resting.x + 12, y: resting.y + 4)
        let f2Start = CGPoint(x: 240, y: 220)
        XCTAssertTrue(arbiter.touchesBegan(
            active: [TouchPointSample(id: f1, location: f1Hold), TouchPointSample(id: f2, location: f2Start)],
            at: 0.30
        ).isEmpty)
        let f2Move1 = CGPoint(x: 265, y: 230)
        XCTAssertEqual(
            arbiter.touchesMoved(
                active: [TouchPointSample(id: f1, location: f1Hold), TouchPointSample(id: f2, location: f2Move1)],
                at: 0.32, zoomScale: 1.0
            ),
            [.dragChanged(delta: CGPoint(x: 25, y: 10), location: f1Hold)]
        )
        // Both fingers moving together use dominant delta (not summed 2x jump).
        let f1Overlap = CGPoint(x: f1Hold.x + 6, y: f1Hold.y)
        let f2Overlap = CGPoint(x: f2Move1.x + 10, y: f2Move1.y)
        XCTAssertEqual(
            arbiter.touchesMoved(
                active: [TouchPointSample(id: f1, location: f1Overlap), TouchPointSample(id: f2, location: f2Overlap)],
                at: 0.34, zoomScale: 1.0
            ),
            [.dragChanged(delta: CGPoint(x: 10, y: 0), location: f1Overlap)]
        )
        // Lift finger 1 while finger 2 remains: stays dragging and hands off cleanly with zero jump.
        XCTAssertTrue(arbiter.touchesEnded(remaining: [TouchPointSample(id: f2, location: f2Overlap)], at: 0.36).isEmpty)
        XCTAssertEqual(arbiter.phase, .singleDrag)
        let f2AfterHandoff = CGPoint(x: f2Overlap.x + 14, y: f2Overlap.y - 6)
        XCTAssertEqual(
            arbiter.touchesMoved(active: [TouchPointSample(id: f2, location: f2AfterHandoff)], at: 0.38, zoomScale: 1.0),
            [.dragChanged(delta: CGPoint(x: 14, y: -6), location: f2AfterHandoff)]
        )
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 0.40), [.dragEnded(location: f2AfterHandoff)])
        XCTAssertEqual(arbiter.phase, .idle)

        // 3. Trackpad tap-and-drag: Tap 1 defers cleanly, Tap 2 + slide cancels Tap 1 and emits a single clean drag.
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 150, y: 150))], at: 1.0).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 1.06).isEmpty)
        XCTAssertNotNil(arbiter.pendingTapDelay)
        arbiter.reset() // Simulates UIKit reset between touches
        XCTAssertNotNil(arbiter.pendingTapDelay)

        let tap2Start = CGPoint(x: 154, y: 152)
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: tap2Start)], at: 1.15).isEmpty)
        XCTAssertEqual(arbiter.phase, .tapDragPending)
        XCTAssertNil(arbiter.pendingTapDelay)
        let tap2Slide = CGPoint(x: 162, y: 152)
        XCTAssertEqual(
            arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: tap2Slide)], at: 1.17, zoomScale: 1.0),
            [.dragBegan(location: tap2Start), .dragChanged(delta: CGPoint(x: 8, y: 0), location: tap2Slide)]
        )
        XCTAssertEqual(arbiter.phase, .singleDrag)
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 1.25), [.dragEnded(location: tap2Slide)])
        XCTAssertNil(arbiter.pendingTapDelay)

        // 4. Standalone tap commits on pendingTapFired; double-tap & triple-tap emit immediately on lift.
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 80, y: 80))], at: 2.0).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 2.05).isEmpty)
        arbiter.reset()
        XCTAssertEqual(arbiter.pendingTapFired(at: 2.23), [.tap(location: CGPoint(x: 80, y: 80))])
        XCTAssertNil(arbiter.pendingTapDelay)

        // Double-click + triple-click
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 120, y: 120))], at: 3.0).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 3.05).isEmpty)
        arbiter.reset()
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 122, y: 121))], at: 3.13).isEmpty)
        XCTAssertEqual(
            arbiter.touchesEnded(remaining: [], at: 3.18),
            [.tap(location: CGPoint(x: 120, y: 120)), .tap(location: CGPoint(x: 122, y: 121))]
        )
        arbiter.reset()
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 121, y: 120))], at: 3.26).isEmpty)
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 3.31), [.tap(location: CGPoint(x: 121, y: 120))])
        XCTAssertNil(arbiter.pendingTapDelay)

        // 5. Distant touch or 2-finger gesture immediately flushes pending tap and does not falsely drag.
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 100))], at: 4.0).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 4.05).isEmpty)
        arbiter.reset()
        XCTAssertEqual(
            arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 200, y: 100))], at: 4.12),
            [.tap(location: CGPoint(x: 100, y: 100))]
        )
        XCTAssertEqual(arbiter.phase, .singleUndecided)
        let panMove = arbiter.touchesMoved(active: [TouchPointSample(id: f1, location: CGPoint(x: 220, y: 100))], at: 4.15, zoomScale: 1.0)
        XCTAssertEqual(arbiter.phase, .singlePan(committed: false))
        XCTAssertTrue(panMove.contains(.cursorPanBegan))
        _ = arbiter.touchesEnded(remaining: [], at: 4.20)

        // 6. Tap-and-hold enters drag without phantom pre-click.
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 160, y: 160))], at: 5.0).isEmpty)
        XCTAssertTrue(arbiter.touchesEnded(remaining: [], at: 5.05).isEmpty)
        arbiter.reset()
        XCTAssertTrue(arbiter.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 162, y: 160))], at: 5.14).isEmpty)
        XCTAssertEqual(arbiter.longPressFired(), [.dragBegan(location: CGPoint(x: 162, y: 160))])
        XCTAssertEqual(arbiter.touchesEnded(remaining: [], at: 5.30), [.dragEnded(location: CGPoint(x: 162, y: 160))])

        // 7. Direct touch mode keeps 0ms tap, tap-then-pan, and clean drag end when primary lifts.
        var direct = RemoteTouchArbiter()
        direct.allowsTapDrag = false
        direct.allowsDragHandoff = false
        XCTAssertTrue(direct.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 100))], at: 0).isEmpty)
        XCTAssertEqual(direct.touchesEnded(remaining: [], at: 0.05), [.tap(location: CGPoint(x: 100, y: 100))])
        XCTAssertNil(direct.pendingTapDelay)
        direct.reset()
        XCTAssertTrue(direct.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 100, y: 100))], at: 0.12).isEmpty)
        XCTAssertEqual(direct.phase, .singleUndecided)
        _ = direct.touchesMoved(active: [TouchPointSample(id: f1, location: CGPoint(x: 120, y: 100))], at: 0.15, zoomScale: 2.0)
        XCTAssertEqual(direct.phase, .singlePan(committed: false))
        _ = direct.touchesEnded(remaining: [], at: 0.20)
        direct.reset()
        XCTAssertTrue(direct.touchesBegan(active: [TouchPointSample(id: f1, location: CGPoint(x: 50, y: 50))], at: 1.0).isEmpty)
        XCTAssertEqual(direct.longPressFired(), [.dragBegan(location: CGPoint(x: 50, y: 50))])
        XCTAssertEqual(
            direct.touchesEnded(remaining: [TouchPointSample(id: f2, location: CGPoint(x: 200, y: 200))], at: 1.3),
            [.dragEnded(location: CGPoint(x: 50, y: 50))]
        )
        XCTAssertEqual(direct.phase, .absorbingLift)
    }

    func testBidirectionalClipboardSyncAvoidsEchoAndHandlesBackgroundConflicts() async {
        final class MockPasteboard: PasteboardBridge, @unchecked Sendable {
            private let lock = NSLock()
            private var _changeCount: Int = 1
            private var _hasStrings: Bool = true
            private var _string: String? = "copied before connect"
            private var _denyRead = false
            private(set) var readCount = 0
            private(set) var writes: [String] = []

            var changeCount: Int { lock.withLock { _changeCount } }
            var hasStrings: Bool { lock.withLock { _hasStrings } }

            func readString() -> String? {
                lock.withLock {
                    readCount += 1
                    return _denyRead ? nil : _string
                }
            }

            @discardableResult
            func writeString(_ text: String) -> Int {
                lock.withLock {
                    _string = text
                    _hasStrings = true
                    _denyRead = false
                    _changeCount += 1
                    writes.append(text)
                    return _changeCount
                }
            }

            func simulateExternalCopy(_ text: String?, hasStrings: Bool = true, denyRead: Bool = false) {
                lock.withLock {
                    _string = text
                    _hasStrings = hasStrings
                    _denyRead = denyRead
                    _changeCount += 1
                }
            }

            var currentString: String? { lock.withLock { _string } }
        }

        let pasteboard = MockPasteboard()
        var sentToRemote: [(String, UInt64)] = []
        let sync = ClipboardSyncController(
            bridge: pasteboard,
            observeNotifications: false,
            initialState: .active,
            activationSettleDelay: .zero,
            pollInterval: 0.25
        ) { text, generation in
            sentToRemote.append((text, generation))
        }

        // 1. Fresh session ready syncs existing local iOS text to remote.
        sync.resetForNewSession()
        sync.sessionDidBecomeReady(generation: 1, enabled: true)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.map(\.0), ["copied before connect"])
        XCTAssertEqual(pasteboard.readCount, 1)

        // 2. Remote copy writes immediately to iOS pasteboard without echoing back.
        sync.receiveRemoteText("copied on Mac 中文", generation: 1)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.currentString, "copied on Mac 中文")
        XCTAssertEqual(pasteboard.writes, ["copied on Mac 中文"])
        sync.handlePasteboardChangedNotification()
        sync.pollIfNeeded(now: 1.0)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.count, 1, "Remote write must not echo back to remote")
        XCTAssertEqual(pasteboard.readCount, 1, "Suppressed changeCount must not even read pasteboard")

        // 3. Swiping out (.active -> .inactive) still lets an in-flight remote copy land on iOS.
        sync.handleScenePhase(.inactive)
        sync.receiveRemoteText("fast copy before swipe", generation: 1)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.currentString, "fast copy before swipe")

        // 4. Going to background + returning without local copy applies deferred remote update.
        sync.handleScenePhase(.background)
        sync.receiveRemoteText("remote while backgrounded", generation: 1)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.currentString, "fast copy before swipe", "Background remote write must wait for active")
        sync.handleScenePhase(.inactive) // returning from background
        sync.handleScenePhase(.active)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.currentString, "remote while backgrounded")
        XCTAssertEqual(sentToRemote.count, 1, "Deferred remote write must not echo")

        // 5. Conflict resolution: remote copy + user copy in another app while backgrounded -> local wins!
        sync.handleScenePhase(.background)
        sync.receiveRemoteText("stale remote during away", generation: 1)
        pasteboard.simulateExternalCopy("fresh from WeChat")
        sync.handleScenePhase(.inactive)
        sync.handleScenePhase(.active)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.currentString, "fresh from WeChat", "Fresh local copy must not be overwritten by deferred remote copy")
        XCTAssertEqual(sentToRemote.last?.0, "fresh from WeChat")

        // 6. Foreground polling detects Universal Clipboard / Split View external copy.
        pasteboard.simulateExternalCopy("from iPad Split View")
        sync.pollIfNeeded(now: 2.0)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.last?.0, "from iPad Split View")

        // 7. Non-text pasteboard item (e.g. image) checks metadata only without calling readString.
        let readsBeforeImage = pasteboard.readCount
        pasteboard.simulateExternalCopy(nil, hasStrings: false)
        sync.pollIfNeeded(now: 3.0)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.readCount, readsBeforeImage, "Non-text pasteboard must not trigger readString prompt")

        // 8. User taps Don't Allow -> never re-prompts for that same changeCount, even across new sessions.
        pasteboard.simulateExternalCopy("secret from Safari", hasStrings: true, denyRead: true)
        sync.pollIfNeeded(now: 4.0)
        await sync.waitForIdleForTesting()
        let readsAfterDeny = pasteboard.readCount
        sync.pollIfNeeded(now: 5.0)
        sync.resetForNewSession()
        sync.sessionDidBecomeReady(generation: 2, enabled: true)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(pasteboard.readCount, readsAfterDeny, "Declined changeCount must never re-prompt")

        // 9. Recovery preserves lastObservedChangeCount; copy made during recovery syncs on ready.
        pasteboard.simulateExternalCopy("allowed again")
        sync.pollIfNeeded(now: 6.0)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.last?.0, "allowed again")
        let countBeforeRecovery = sentToRemote.count
        sync.sessionDidPause()
        sync.sessionDidBecomeReady(generation: 2, enabled: true)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.count, countBeforeRecovery, "Unchanged pasteboard must not re-send after recovery")
        sync.sessionDidPause()
        pasteboard.simulateExternalCopy("copied while reconnecting")
        sync.sessionDidBecomeReady(generation: 3, enabled: true)
        await sync.waitForIdleForTesting()
        XCTAssertEqual(sentToRemote.last?.0, "copied while reconnecting")
        XCTAssertEqual(sentToRemote.last?.1, 3)
    }

    func testBackgroundLaunchAndInactivePeekKeepServicesStoppedUntilActive() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(
            storageDirectory: directory,
            startServices: true,
            initialApplicationState: .background
        )
        defer {
            model.background()
            model.disconnect()
            try? FileManager.default.removeItem(at: directory)
        }

        XCTAssertTrue(model.isBackgrounded)
        XCTAssertFalse(model.servicesStarted)
        XCTAssertNil(model.pathMonitor)
        XCTAssertEqual(model.cloudSync?.isRunning, false)
        XCTAssertEqual(model.displayLink?.isPaused, true)

        // Initial .background phase or a .background -> .inactive peek must not wake services.
        model.handleScenePhase(.background)
        model.handleScenePhase(.inactive)
        XCTAssertTrue(model.isBackgrounded)
        XCTAssertFalse(model.servicesStarted)
        XCTAssertNil(model.pathMonitor)
        XCTAssertEqual(model.cloudSync?.isRunning, false)
        XCTAssertEqual(model.displayLink?.isPaused, true)

        // Becoming .active starts foreground services, while displayLink stays paused off-session.
        model.handleScenePhase(.active)
        XCTAssertFalse(model.isBackgrounded)
        XCTAssertTrue(model.servicesStarted)
        XCTAssertNotNil(model.pathMonitor)
        XCTAssertEqual(model.cloudSync?.isRunning, true)
        XCTAssertEqual(model.displayLink?.isPaused, true, "DisplayLink must stay paused while not in a session")

        model.presentingSession = true
        XCTAssertEqual(model.displayLink?.isPaused, false)

        // Returning to background stops NWPathMonitor, pauses CloudSync, and pauses DisplayLink.
        model.handleScenePhase(.background)
        XCTAssertTrue(model.isBackgrounded)
        XCTAssertFalse(model.servicesStarted)
        XCTAssertNil(model.pathMonitor)
        XCTAssertEqual(model.cloudSync?.isRunning, false)
        XCTAssertEqual(model.cloudSync?.hasActiveTimer, false)
        XCTAssertEqual(model.displayLink?.isPaused, true)
    }

    func testWaitingForPromptAndBoundedKeepAliveSuspendCleanly() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        model.backgroundKeepAliveLimit = .milliseconds(50)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }

        var draft = ConnectionDraft()
        draft.protocol = .vnc
        draft.host = "127.0.0.1"
        draft.port = "5999"
        try model.connect(draft)
        model.needsPIN = true
        model.isConnecting = false

        // Waiting for PIN/certificate prompt enters bounded keepalive and suspends on timer expiry.
        model.handleScenePhase(.background)
        XCTAssertTrue(model.isBackgrounded)
        for _ in 0..<40 where !model.suspendedInBackground {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(model.suspendedInBackground, "Waiting prompt must suspend once keepalive window ends")
        XCTAssertEqual(model.backgroundTask, .invalid)

        // A transient .inactive peek while backgrounded must not trigger seamless reconnect.
        model.handleScenePhase(.inactive)
        XCTAssertTrue(model.isBackgrounded)
        XCTAssertTrue(model.suspendedInBackground)
        XCTAssertFalse(model.recovering)

        // Returning to .active resumes the suspended session cleanly.
        model.handleScenePhase(.active)
        XCTAssertFalse(model.isBackgrounded)
        XCTAssertFalse(model.suspendedInBackground)
        XCTAssertTrue(model.recovering)
        XCTAssertFalse(model.needsPIN)
    }
}
