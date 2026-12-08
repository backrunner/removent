import XCTest
@testable import RemoventMobile

@MainActor
final class ControllerTests: XCTestCase {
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
        XCTAssertEqual(model.error, L("Saved credentials were rejected. Close this session and edit the connection to update them.", "已保存的凭据未通过验证，请关闭会话并编辑连接以更新凭据。"))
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
            for bookmark in model.bookmarks { model.delete(bookmark) }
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
        XCTAssertThrowsError(try model.validate(edit))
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
        try model.connect(draft)
        model.ready = true
        model.isConnecting = false

        model.background()
        // Simulate session terminating while in the background.
        model.ready = false
        model.isConnecting = false
        model.recovering = false
        model.error = "Connection interrupted"

        model.foreground()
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

        // Render each OS default cursor and confirm valid geometry and OS-distinct fill color.
        func sampleLuminance(_ appearance: RemoteCursorAppearance, atPoint pt: CGPoint) -> CGFloat {
            guard let cg = appearance.image.cgImage else { return -1 }
            let scale = appearance.image.scale
            let px = min(max(0, Int(round(pt.x * scale))), cg.width - 1)
            let py = min(max(0, Int(round(pt.y * scale))), cg.height - 1)
            var rgba = [UInt8](repeating: 0, count: 4)
            let ctx = CGContext(data: &rgba, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            ctx.draw(cg, in: CGRect(x: -px, y: -(cg.height - 1 - py), width: cg.width, height: cg.height))
            return (0.299 * CGFloat(rgba[0]) + 0.587 * CGFloat(rgba[1]) + 0.114 * CGFloat(rgba[2])) / 255.0
        }

        let macCursor = RemoteCursorRenderer.defaultCursor(for: .macOS)
        let winCursor = RemoteCursorRenderer.defaultCursor(for: .windows)
        let linuxCursor = RemoteCursorRenderer.defaultCursor(for: .linux)
        let androidCursor = RemoteCursorRenderer.defaultCursor(for: .android)
        for cursor in [macCursor, winCursor, linuxCursor, androidCursor] {
            XCTAssertGreaterThan(cursor.size.width, 16)
            XCTAssertGreaterThan(cursor.size.height, 16)
            XCTAssertGreaterThan(cursor.hotspot.x, 0)
            XCTAssertGreaterThan(cursor.hotspot.y, 0)
            XCTAssertLessThan(cursor.hotspot.x, cursor.size.width / 2)
            XCTAssertLessThan(cursor.hotspot.y, cursor.size.height / 2)
        }
        // Sample inside the arrow body (offset from top-left tip hotspot):
        // macOS arrow interior is black; Windows Aero arrow interior is white.
        let bodySample = CGPoint(x: macCursor.hotspot.x + 2.5, y: macCursor.hotspot.y + 8.0)
        XCTAssertLessThan(sampleLuminance(macCursor, atPoint: bodySample), 0.15, "macOS pointer interior must be black")
        XCTAssertGreaterThan(sampleLuminance(winCursor, atPoint: bodySample), 0.85, "Windows pointer interior must be white")

        // Verify dynamic RGBA cursor bitmap scaling (1x 32px and 2x 64px HiDPI).
        let small = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 32, height: 32, hotspotX: 4, hotspotY: 6, rgba: Data(repeating: 255, count: 32 * 32 * 4)
        ))
        XCTAssertEqual(small.size, CGSize(width: 32, height: 32))
        XCTAssertEqual(small.hotspot, CGPoint(x: 4, y: 6))

        let hidpi = try XCTUnwrap(RemoteCursorRenderer.bitmapCursor(
            width: 64, height: 64, hotspotX: 8, hotspotY: 12, rgba: Data(repeating: 255, count: 64 * 64 * 4)
        ))
        XCTAssertEqual(hidpi.size, CGSize(width: 32, height: 32))
        XCTAssertEqual(hidpi.hotspot, CGPoint(x: 4, y: 6))

        // Verify CanvasView switches OS cursor and applies dynamic bitmap/default updates.
        let canvas = CanvasView()
        canvas.hostOS = .windows
        XCTAssertGreaterThan(sampleLuminance(canvas.cursorAppearance, atPoint: bodySample), 0.85)
        canvas.applyCursor(.bitmap(width: 24, height: 24, hotspotX: 12, hotspotY: 12, rgba: Data(repeating: 255, count: 24 * 24 * 4)))
        XCTAssertEqual(canvas.cursorAppearance.hotspot, CGPoint(x: 12, y: 12))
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
}
