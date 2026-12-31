import XCTest
import dnssd

/// Accessibility can return 43.99999999999994 after converting a 44 pt frame to screen coordinates.
func assertMinimumTouchLength(_ length: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertGreaterThanOrEqual(length, 44 - 0.000001, file: file, line: line)
}

@MainActor
final class ConnectionTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        XCUIDevice.shared.orientation = .portrait
    }

    func testRelayFormUsesSNIAndAccessPasswordWithoutFingerprints() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        let relay = app.switches["useRelay"]
        XCTAssertTrue(relay.waitForExistence(timeout: 5))
        relay.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        let sni = app.textFields["relayServerName"]
        for _ in 0..<4 where !sni.isHittable { app.swipeUp() }
        XCTAssertTrue(sni.isHittable)
        XCTAssertFalse(app.textFields["hostFingerprint"].exists)
        let verify = app.switches["verifyRelayCertificate"]
        for _ in 0..<4 where !verify.isHittable { app.swipeUp() }
        XCTAssertTrue(verify.isHittable)
        XCTAssertEqual(verify.value as? String, "1")
        capture(app, "Relay SNI with optional certificate verification")
        verify.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(verify.value as? String, "0")
        let warning = app.staticTexts["relayVerificationWarning"]
        XCTAssertTrue(warning.waitForExistence(timeout: 4))
        XCTAssertEqual(warning.label, "The connection is encrypted, but the relay's identity is not verified.")
        XCTAssertGreaterThanOrEqual(warning.frame.minY, verify.frame.maxY)
        XCTAssertLessThanOrEqual(warning.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture(app, "Relay verification warning above connect")
        XCTAssertFalse(app.buttons["Advanced: certificate fingerprints"].exists)
        let password = app.secureTextFields["connectionPassword"]
        for _ in 0..<4 where !password.isHittable { app.swipeUp() }
        XCTAssertTrue(password.isHittable)
        XCTAssertEqual(password.label, "Relay access password")
        XCTAssertFalse(app.staticTexts["Controller token"].exists)
        XCTAssertFalse(app.textFields["hostFingerprint"].exists)
        capture(app, "Relay SNI and access password without fingerprints")
    }

    func testFirstConnectionConfirmationCanBeCancelledAndRemembered() async throws {
        let (data, _) = try await URLSession.shared.data(from: URL(string:"http://127.0.0.1:48690")!)
        let fixture = try JSONSerialization.jsonObject(with:data) as! [String:Any]
        guard fixture["auth_mode"] as? String == "none" else { throw XCTSkip("No-auth synthetic fixture required") }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]; host.tap(); host.typeText("127.0.0.1")
        let port = app.textFields["connectionPort"]; port.tap()
        port.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue,count:5)+"48689")
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout:8))
        capture(app, "Confirm first computer connection")
        app.alerts.buttons["Cancel"].tap()
        let reconnect = app.buttons["Reconnect"]
        XCTAssertTrue(reconnect.waitForExistence(timeout:5)); reconnect.tap()
        XCTAssertTrue(trust.waitForExistence(timeout:8)); trust.tap()
        let connected = NSPredicate(format:"label == %@", "Connected")
        await fulfillment(of:[expectation(for:connected, evaluatedWith:app.staticTexts["sessionStatus"])], timeout:20)
        app.buttons["disconnectButton"].tap()
        let bookmark = app.buttons.matching(NSPredicate(format:"identifier BEGINSWITH %@", "savedConnection-")).firstMatch
        XCTAssertTrue(bookmark.waitForExistence(timeout:5)); bookmark.tap()
        await fulfillment(of:[expectation(for:connected, evaluatedWith:app.staticTexts["sessionStatus"])], timeout:20)
        XCTAssertFalse(trust.exists)
        app.buttons["disconnectButton"].tap()
    }

    func testConsecutiveRelayAndComputerTrustPrompts() async throws {
        let (data, _) = try await URLSession.shared.data(from:URL(string:"http://127.0.0.1:48690")!)
        let fixture = try JSONSerialization.jsonObject(with:data) as! [String:Any]
        guard fixture["relay"] as? Bool == true else { throw XCTSkip("Local relay fixture required") }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        app.textFields["connectionHost"].tap(); app.textFields["connectionHost"].typeText("office")
        app.buttons["dismissKeyboard"].tap()
        let relay = app.switches["useRelay"]
        relay.coordinate(withNormalizedOffset: CGVector(dx:0.9, dy:0.5)).tap()
        let endpoint = app.textFields["relayEndpoint"]
        for _ in 0..<4 where !endpoint.isHittable { app.swipeUp() }
        endpoint.tap(); endpoint.typeText("removent://127.0.0.1:48691")
        app.buttons["dismissKeyboard"].tap()
        let transport = app.buttons["relayTransport"]
        for _ in 0..<4 where !transport.isHittable { app.swipeUp() }
        transport.tap(); app.buttons["VPS / QUIC"].tap()
        let password = app.secureTextFields["connectionPassword"]
        for _ in 0..<4 where !password.isHittable { app.swipeUp() }
        password.tap(); password.typeText(String(repeating:"22", count:32))
        app.buttons["dismissKeyboard"].tap(); app.buttons["connectButton"].tap()
        XCTAssertTrue(app.alerts.staticTexts["Trust this relay?"].waitForExistence(timeout:10))
        capture(app, "First relay trust confirmation")
        app.alerts.buttons["Trust and connect"].tap()
        XCTAssertTrue(app.alerts.staticTexts["Trust this computer?"].waitForExistence(timeout:10))
        capture(app, "Computer trust after relay confirmation")
        app.alerts.buttons["Cancel"].tap()
        let reconnect = app.buttons["Reconnect"]
        XCTAssertTrue(reconnect.waitForExistence(timeout:5)); reconnect.tap()
        XCTAssertTrue(app.alerts.staticTexts["Trust this computer?"].waitForExistence(timeout:10))
        XCTAssertFalse(app.alerts.staticTexts["Trust this relay?"].exists)
        app.alerts.buttons["Trust and connect"].tap()
        let connected = NSPredicate(format:"label == %@", "Connected")
        await fulfillment(of:[expectation(for:connected, evaluatedWith:app.staticTexts["sessionStatus"])], timeout:20)
        app.buttons["disconnectButton"].tap()
        let saved = app.buttons.matching(NSPredicate(format:"identifier BEGINSWITH %@", "savedConnection-")).firstMatch
        XCTAssertTrue(saved.waitForExistence(timeout:5)); saved.tap()
        await fulfillment(of:[expectation(for:connected, evaluatedWith:app.staticTexts["sessionStatus"])], timeout:20)
        XCTAssertFalse(app.alerts.firstMatch.exists)
        app.buttons["disconnectButton"].tap()
    }

    func testConnectByInvitationCodeVideoInputAndRememberedReconnect() async throws {
        let url = URL(string: "http://127.0.0.1:48690")!
        guard let (data, _) = try? await URLSession.shared.data(from: url),
              let initial = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let code = initial["invitation"] as? String else {
            throw XCTSkip("Start a fresh fixture with REMOVENT_FIXTURE_INVITATION=loopback")
        }
        continueAfterFailure = false
        XCTAssertEqual(code.count, 12)
        var registration: DNSServiceRef?
        defer { if let registration { DNSServiceRefDeallocate(registration) } }
        if let advertisement = initial["local_advertisement"] as? [String: Any] {
            // Exercise the production Bonjour lookup without opening a LAN listener.
            // Only the public locator and expiration belong in the TXT record.
            let locator = try XCTUnwrap(advertisement["locator"] as? String)
            let expires = try XCTUnwrap(advertisement["expires_at_unix"] as? Int)
            let record = NetService.data(fromTXTRecord: ["pair": Data(locator.utf8), "pair-exp": Data(String(expires).utf8)])
            let result = record.withUnsafeBytes { bytes in
                DNSServiceRegister(&registration, 0, kDNSServiceInterfaceIndexLocalOnly, "Mobile Test Computer",
                                   "_removent._udp", "local.", "localhost.", UInt16(48689).bigEndian,
                                   UInt16(bytes.count), bytes.baseAddress, nil, nil)
            }
            XCTAssertEqual(Int(result), kDNSServiceErr_NoError)
        }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap(); host.typeText(code)
        XCTAssertFalse(app.textFields["connectionPort"].exists)
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        self.capture(app, "Connect by invitation code")
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        if trust.waitForExistence(timeout: 5) { capture(app, "First connection confirmation"); trust.tap() }
        let status = app.staticTexts["sessionStatus"]
        let connected = NSPredicate(format: "label == %@", "Connected")
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 25)
        XCTAssertFalse(app.textFields["pairingPIN"].exists)
        let canvas = app.otherElements["remoteCanvas"]
        let frames = NSPredicate { _, _ in (Int(canvas.value as? String ?? "0") ?? 0) > 3 }
        await fulfillment(of: [expectation(for: frames, evaluatedWith: canvas)], timeout: 15)
        canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        showControls(app)
        app.buttons["Esc"].tap()
        self.capture(app, "Invitation paired desktop")
        let (finalData, _) = try await URLSession.shared.data(from: url)
        let final = try JSONSerialization.jsonObject(with: finalData) as! [String:Any]
        XCTAssertTrue(final["invitation"] is NSNull, "Successful authentication consumes invitation")
        XCTAssertGreaterThan(final["inputs"] as? Int ?? 0, initial["inputs"] as? Int ?? 0)
        XCUIDevice.shared.press(.home); app.activate()
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 20)
        XCTAssertFalse(app.textFields["pairingPIN"].exists, "Remembered controller must automatically recover without re-pairing")
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        let destination = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'savedConnection-'")).firstMatch
        XCTAssertTrue(destination.waitForExistence(timeout: 5), "Remembering the computer must save its resolved address")
        XCTAssertTrue(destination.label.contains(":48689"))
        XCTAssertFalse(destination.label.contains(code), "One-time code must not appear as a saved destination")
        destination.tap()
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 20)
        XCTAssertFalse(app.textFields["pairingPIN"].exists)
        app.buttons["disconnectButton"].tap()
    }

    func testCloudSyncConfigurationAndOptOut() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["Settings"].tap()
        let settings = app.buttons["cloudSettings"]
        for _ in 0..<4 where !settings.isHittable { app.swipeUp() }
        settings.tap()
        let toggle = app.switches["cloudSyncToggle"]
        for _ in 0..<4 where !toggle.isHittable { app.swipeUp() }
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        if toggle.value as? String == "1" { toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap() }
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        func status(_ value: String) -> XCUIElement {
            // LabeledContent exposes the combined "Status, <value>" to VoiceOver.
            app.staticTexts.matching(NSPredicate(format: "identifier == %@ AND label ENDSWITH %@", "cloudSyncStatus", value)).firstMatch
        }
        XCTAssertTrue(status("Unavailable").waitForExistence(timeout: 8))
        let detail = app.staticTexts["cloudSyncDetail"]
        XCTAssertTrue(detail.label.contains("iCloud is unavailable in this build"))
        XCTAssertTrue(detail.isHittable)
        XCTAssertFalse(app.buttons["cloudSyncNow"].exists)
        let capture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        capture.name = "iCloud settings with configuration status"; capture.lifetime = .keepAlways; add(capture)
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertTrue(status("Off").waitForExistence(timeout: 5))
        XCTAssertFalse(detail.exists)
        app.navigationBars["iCloud"].buttons.element(boundBy: 0).tap()
        app.buttons["Done"].tap()
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout: 5))
    }

    func testVNCVideoAndInput() async throws { try await compatibility("VNC") }
    func testRDPVideoAndInput() async throws { try await compatibility("RDP") }

    private func compatibility(_ proto: String) async throws {
        let url = URL(string: proto == "RDP" ? "http://127.0.0.1:3393" : "http://127.0.0.1:3392")!
        guard let (data,_) = try? await URLSession.shared.data(from:url),
            let initial = try JSONSerialization.jsonObject(with:data) as? [String:Any],
            let before = initial[proto.lowercased()] as? Int else {
            throw XCTSkip("Synthetic compatibility fixtures are not running")
        }
        let port = proto == "RDP" ? try String(XCTUnwrap(initial["port"] as? Int)) : "5901"
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.buttons["Settings"].tap()
        app.buttons["touchModePicker"].tap()
        app.buttons["Direct touch"].tap()
        openConnectionAfterSettings(app, doneTitle: "Done")
        app.buttons[proto].tap()
        let host = app.textFields["connectionHost"]; host.tap(); host.typeText("127.0.0.1")
        let portField = app.textFields["connectionPort"]
        portField.coordinate(withNormalizedOffset: CGVector(dx: 0.98, dy: 0.5)).tap()
        portField.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue,count:4)+port)
        XCTAssertEqual(portField.value as? String, port)
        if proto == "RDP" {
            app.buttons["dismissKeyboard"].tap()
            let username = app.textFields["connectionUsername"]
            for _ in 0..<4 where !username.isHittable { app.swipeUp() }
            username.tap()
            username.typeText("testuser\n")
            app.secureTextFields["connectionPassword"].typeText("test-password")
            app.buttons["dismissKeyboard"].tap()
            let allow = app.switches["allowUntrustedCertificate"]
            for _ in 0..<4 where !allow.isHittable { app.swipeUp() }
            XCTAssertEqual(allow.value as? String, "0")
            // The loopback-only fixture creates a new self-signed certificate on every run.
            allow.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            XCTAssertEqual(allow.value as? String, "1")
        }
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        app.buttons["connectButton"].tap()
        let status = app.staticTexts["sessionStatus"]
        await fulfillment(of:[expectation(for:NSPredicate(format:"label == %@","Connected"),evaluatedWith:status)],timeout:35)
        if proto == "RDP" {
            // System AutoFill has its own language and may offer to save the
            // synthetic login. Never store test credentials in Passwords.
            let later = app.buttons.matching(NSPredicate(format: "label IN %@", ["Not Now", "以后"])).firstMatch
            if later.waitForExistence(timeout: 1) { later.tap() }
        }
        let canvas = app.otherElements["remoteCanvas"]
        await fulfillment(of:[expectation(for:NSPredicate { _,_ in (Int(canvas.value as? String ?? "0") ?? 0)>3 },evaluatedWith:canvas)],timeout:15)
        if proto == "VNC" {
            let reveal = app.buttons["showSessionControls"]
            XCTAssertTrue(reveal.waitForExistence(timeout: 8))
            XCUIDevice.shared.orientation = .landscapeLeft
            // In immersive mode the keyboard remains a single tap away.
            app.buttons["remoteKeyboard"].tap()
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
            let overview = canvas.scrollViews["remoteViewport"].frame
            let wholeDesktop = canvas.images["remotePicture"].frame
            XCTAssertTrue(overview.insetBy(dx: -1, dy: -1).contains(wholeDesktop))
            XCTAssertEqual(wholeDesktop.width / wholeDesktop.height, 640.0 / 360, accuracy: 0.02)
            capture(app, "Typing before selecting a field")
            app.buttons["remoteKeyboard"].tap()
            XCUIDevice.shared.orientation = .portrait
            XCTAssertTrue(reveal.waitForExistence(timeout: 8))
            let center = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            func pointerEvents() async throws -> [[Int]] {
                let (data, _) = try await URLSession.shared.data(from: url)
                let status = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
                return try XCTUnwrap(status["pointers"] as? [[Int]])
            }
            center.tap()
            let direct = try await pointerEvents()
            XCTAssertEqual(direct.suffix(2).map { $0[0] }, [1, 0])
            XCTAssertEqual(direct.last?[1] ?? -1, 320, accuracy: 3)
            XCTAssertTrue(reveal.exists)
            XCTAssertFalse(app.buttons["sessionMenu"].isHittable)
            canvas.images["remotePicture"].twoFingerTap()
            let right = try await pointerEvents()
            XCTAssertEqual(right.suffix(2).map { $0[0] }, [4, 0])
            if UIDevice.current.userInterfaceIdiom == .pad {
                let target = canvas.images["remotePicture"].coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.5))
                target.hover()
                let (startData, _) = try await URLSession.shared.data(from: url)
                let start = try XCTUnwrap(JSONSerialization.jsonObject(with: startData) as? [String: Any])
                target.scroll(byDeltaX: 0, deltaY: 70)
                let (endData, _) = try await URLSession.shared.data(from: url)
                let end = try XCTUnwrap(JSONSerialization.jsonObject(with: endData) as? [String: Any])
                let newCount = try XCTUnwrap(end["vnc"] as? Int) - XCTUnwrap(start["vnc"] as? Int)
                let scrolled = try XCTUnwrap(end["pointers"] as? [[Int]])
                // The fixture can outlive a test run and retains a rolling history.
                let wheel = try XCTUnwrap(scrolled.suffix(max(0, newCount)).last(where: { $0[0] & 24 != 0 }))
                XCTAssertEqual(wheel[1], 256, accuracy: 3)
                XCTAssertEqual(wheel[2], 180, accuracy: 3)
            }

            zoomIn(on: canvas.images["remotePicture"])
            let target = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.72, dy: 0.5))
            center.tap()
            let zoomed = try await pointerEvents()
            center.press(forDuration: 0.05, thenDragTo: target)
            center.tap()
            let panned = try await pointerEvents()
            XCTAssertLessThan(try XCTUnwrap(panned.last)[1], try XCTUnwrap(zoomed.last)[1] - 10)

            reveal.tap()
            app.buttons["sessionMenu"].tap()
            app.buttons["Fit to screen"].tap()
            center.tap()
            let fitted = try await pointerEvents()
            XCTAssertEqual(fitted.last?[1] ?? -1, 320, accuracy: 3)
            // At fitted scale, keep a lower field visible and preserve its remote
            // coordinates after translating the picture into the typing viewport.
            XCUIDevice.shared.orientation = .landscapeLeft
            let lower = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.68))
            lower.tap()
            let selectedEvents = try await pointerEvents()
            let selected = try XCTUnwrap(selectedEvents.last)
            capture(app, "Landscape input target before typing")
            showControls(app)
            app.buttons["remoteKeyboard"].tap()
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
            let visible = canvas.scrollViews["remoteViewport"]
            XCTAssertLessThan(visible.frame.maxY, lower.screenPoint.y)
            capture(app, "Landscape input target above keyboard")
            let fieldAfterMove = visible.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            fieldAfterMove.tap()
            let translatedEvents = try await pointerEvents()
            let translated = try XCTUnwrap(translatedEvents.last)
            XCTAssertEqual(translated[1], selected[1], accuracy: 2)
            XCTAssertEqual(translated[2], selected[2], accuracy: 2)
            fieldAfterMove.press(forDuration: 0.05, thenDragTo: fieldAfterMove.withOffset(CGVector(dx: 0, dy: 35)))
            fieldAfterMove.tap()
            let pannedWhileTypingEvents = try await pointerEvents()
            let pannedWhileTyping = try XCTUnwrap(pannedWhileTypingEvents.last)
            XCTAssertLessThan(pannedWhileTyping[2], translated[2] - 10)
            app.buttons["remoteKeyboard"].tap()
            XCUIDevice.shared.orientation = .portrait
            showControls(app)
            app.buttons["sessionMenu"].tap()
            let auto = app.switches["automaticRemoteKeyboard"]
            XCTAssertTrue(auto.waitForExistence(timeout: 5))
            XCTAssertFalse(auto.isEnabled)
            XCTAssertTrue(app.switches["keepRemoteInputVisible"].isEnabled)
            app.buttons["touchModePicker"].tap()
            app.buttons["Trackpad"].tap()
            app.buttons["Done"].tap()
            // Move and click using the letterbox as a touchpad surface.
            let start = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.15, dy: 0.3))
            let end = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.3))
            start.press(forDuration: 0.05, thenDragTo: end)
            let moved = try await pointerEvents()
            XCTAssertEqual(moved.last?[0], 0)
            XCTAssertGreaterThan(try XCTUnwrap(moved.last)[1], 330)
            start.tap()
            // Trackpad taps wait briefly for a possible tap-and-drag.
            var clicked = try await pointerEvents()
            let deadline = ContinuousClock.now + .seconds(2)
            while clicked.suffix(2).map({ $0[0] }) != [1, 0] && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(30))
                clicked = try await pointerEvents()
            }
            XCTAssertEqual(clicked.suffix(2).map { $0[0] }, [1, 0])
            XCTAssertEqual(clicked.last, moved.last)
            showControls(app)
            app.buttons["remoteKeyboard"].tap()
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
            canvas.scrollViews["remoteViewport"].coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.35)).tap()
            let trackpadClick = try await pointerEvents()
            XCTAssertEqual(trackpadClick.last, clicked.last, "Opening the keyboard must keep the trackpad click target")
            app.buttons["remoteKeyboard"].tap()
            start.press(forDuration: 0.6, thenDragTo: end)
            let dragged = try await pointerEvents()
            XCTAssertEqual(dragged.last?[0], 0)
            XCTAssertEqual(dragged.dropLast().last?[0], 1)
            XCTAssertGreaterThan(try XCTUnwrap(dragged.last)[1], try XCTUnwrap(clicked.last)[1] + 20)
        }
        showControls(app)
        app.buttons["Esc"].tap()
        let screenshot = XCTAttachment(screenshot:XCUIScreen.main.screenshot()); screenshot.name = "\(proto) mobile connected"
        screenshot.lifetime = .keepAlways; add(screenshot)
        let deadline = ContinuousClock.now + .seconds(3)
        var delivered = before
        while delivered == before && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
            let (data, _) = try await URLSession.shared.data(from: url)
            let counters = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            delivered = try XCTUnwrap(counters[proto.lowercased()] as? Int)
        }
        XCTAssertGreaterThan(delivered, before)
        showControls(app)
        app.buttons["disconnectButton"].tap()
    }
    func testManualConnectionValidationAndCancellation() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        XCTAssertTrue(host.waitForExistence(timeout:5))
        host.tap(); host.typeText("127.0.0.1")
        // Cancel is available at every stage of the connection form.
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout:5))
    }

    func testDisabledDiscoveryCanBeConfiguredFromHome() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)"]
        app.launch()
        app.buttons["Settings"].tap()
        app.buttons["LAN discovery"].tap()
        for name in ["Removent", "VNC", "RDP"] {
            let toggle = app.switches[name]
            if toggle.value as? String == "1" {
                toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            }
        }
        app.navigationBars["LAN discovery"].buttons.element(boundBy: 0).tap()
        app.buttons["Done"].tap()
        app.buttons["Configure discovery"].tap()
        let vnc = app.switches["VNC"]
        XCTAssertEqual(vnc.value as? String, "0")
        vnc.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(vnc.value as? String, "1")
        app.navigationBars["LAN discovery"].buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Configure discovery"].exists)
    }

    func testSaveAndRemoveIPv6ConnectionUsingRowTouchTargets() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        XCTAssertEqual(host.label, "Address or connection code")
        let row = app.cells.containing(.textField, identifier: "connectionHost").firstMatch
        row.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.25)).tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        host.typeText("2001:db8::42")
        app.buttons["saveConnectionButton"].tap()
        let saved = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'savedConnection-'")).firstMatch
        XCTAssertTrue(saved.waitForExistence(timeout: 5))
        XCTAssertTrue(saved.label.contains("[2001:db8::42]:48688"))
        saved.swipeLeft()
        app.buttons["Delete"].tap()
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 3))
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(saved.wait(for: \.isHittable, toEqual: true, timeout: 5))
        let actions = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'bookmarkActions-'")).firstMatch
        assertMinimumTouchLength(actions.frame.width)
        actions.tap()
        app.buttons["Delete"].tap()
        app.alerts.buttons["Delete"].tap()
        XCTAssertTrue(saved.waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["emptyAddConnection"].isHittable)
    }

    func testSessionControlsNavigationAndClipboardDoNotClickTheDesktop() async throws {
        let url = URL(string: "http://127.0.0.1:48690")!
        func fixture() async throws -> [String: Any] {
            let (data, _) = try await URLSession.shared.data(from: url)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        guard let initial = try? await fixture(), initial["auth_mode"] as? String == "none",
              initial["mobile_host"] as? Bool != true else {
            throw XCTSkip("Start the desktop mobile_fixture with REMOVENT_FIXTURE_AUTH=none")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
                               "-touchMode", "direct", "-clipboardEnabled", "YES"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:48689")
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout: 8))
        trust.tap()
        let status = app.staticTexts["sessionStatus"]
        XCTAssertTrue(status.wait(for: \.label, toEqual: "Connected", timeout: 15))
        let before = try await fixture()
        let hide = app.buttons["hideSessionControls"]
        let reveal = app.buttons["showSessionControls"]
        assertMinimumTouchLength(hide.frame.width)
        assertMinimumTouchLength(hide.frame.height)
        hide.tap()
        XCTAssertTrue(reveal.waitForExistence(timeout: 3))
        let keyboardButton = app.buttons["remoteKeyboard"]
        XCTAssertTrue(keyboardButton.isHittable)
        assertMinimumTouchLength(keyboardButton.frame.width)
        assertMinimumTouchLength(keyboardButton.frame.height)
        capture(app, "Manually hidden session controls")
        keyboardButton.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        keyboardButton.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        showControls(app)
        app.buttons["sessionMenu"].tap()
        app.buttons["Touch gestures"].tap()
        XCTAssertTrue(app.staticTexts["Tap the target"].waitForExistence(timeout: 5))
        app.navigationBars["Touch gestures"].buttons.element(boundBy: 0).tap()
        let list = app.collectionViews["sessionActionsList"]
        XCTAssertTrue(list.waitForExistence(timeout: 5))
        let clipboard = app.buttons["Clipboard"]
        for _ in 0..<4 where !clipboard.isHittable { list.swipeUp() }
        clipboard.tap()
        let editor = app.textViews["Clipboard text"]
        let send = app.buttons["Send text"]
        XCTAssertFalse(send.isEnabled)
        editor.tap()
        let marker = "removent-" + UUID().uuidString.prefix(8).lowercased()
        editor.typeText(marker)
        XCTAssertTrue(send.isEnabled)
        capture(app, "Clipboard editor with keyboard")
        send.tap()
        XCTAssertTrue(editor.waitForNonExistence(timeout: 5))
        var result = try await fixture()
        for _ in 0..<20 where result["clipboard"] as? String != marker {
            try await Task.sleep(for: .milliseconds(100))
            result = try await fixture()
        }
        XCTAssertTrue(result["clipboard"] as? String == marker, "The fixture should receive the submitted text")
        XCTAssertEqual(result["inputs"] as? Int, before["inputs"] as? Int, "Local controls must not inject remote input")
        showControls(app)
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.otherElements["remoteCanvas"].waitForNonExistence(timeout: 5))
    }

    func testGameModeForwardsWithoutEchoAndReleasesOnExit() async throws {
        let url = URL(string: "http://127.0.0.1:48690")!
        func status() async throws -> [String: Any] {
            let (data, _) = try await URLSession.shared.data(from: url)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        guard let initial = try? await status(), initial["auth_mode"] as? String == "none",
              initial["gamepad"] as? Bool == true else {
            throw XCTSkip("Start mobile_fixture with REMOVENT_FIXTURE_AUTH=none and REMOVENT_FIXTURE_GAMEPAD=1")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)",
                               "-AppleLocale", "en_US", "-touchMode", "direct"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:48689")
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout: 8))
        trust.tap()
        XCTAssertTrue(app.staticTexts["sessionStatus"].wait(for: \.label, toEqual: "Connected", timeout: 15))
        let before = try await status()
        let start = try XCTUnwrap(before["gamepad_reports"] as? [Any]).count
        XCTAssertEqual(before["gamepad_watching"] as? Bool, false)
        showControls(app)
        app.buttons["sessionMenu"].tap()
        let list = app.collectionViews["sessionActionsList"]
        XCTAssertTrue(list.waitForExistence(timeout: 5))
        func scrollTo(_ control: XCUIElement) {
            for _ in 0..<4 {
                if control.isHittable && control.frame.midY < list.frame.maxY - 8 { break }
                let point = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.76))
                point.press(forDuration: 0.05, thenDragTo: point.withOffset(CGVector(dx: 0, dy: -115)),
                            withVelocity: .slow, thenHoldForDuration: 0.1)
            }
        }
        for name in ["gameMode", "mirrorGamepad"] {
            let toggle = app.switches[name]
            scrollTo(toggle)
            XCTAssertEqual(toggle.value as? String, "0")
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            XCTAssertEqual(toggle.value as? String, "1")
        }
        capture(app, "Game mode settings")
        app.buttons["Done"].tap()
        let a = app.buttons["padA"]
        let b = app.buttons["padB"]
        XCTAssertTrue(a.waitForExistence(timeout: 5))
        await fulfillment(of: [expectation(for: NSPredicate { _, _ in b.value as? String == "Computer" }, evaluatedWith: b)], timeout: 5)
        capture(app, "Game mode portrait")
        let picture = app.otherElements["remoteCanvas"].images["remotePicture"]
        XCTAssertLessThanOrEqual(picture.frame.maxY, app.buttons["padLT"].frame.minY)
        a.tap()
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(a.isHittable)
        capture(app, "Game mode landscape")
        let stick = app.buttons["padLeftStick"]
        let center = stick.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        center.press(forDuration: 0.1, thenDragTo: center.withOffset(CGVector(dx: 45, dy: 0)))
        app.buttons["toggleGamepad"].tap()
        XCTAssertTrue(a.waitForNonExistence(timeout: 3))
        app.buttons["toggleGamepad"].tap()
        XCTAssertTrue(a.waitForExistence(timeout: 3))
        app.buttons["exitGameMode"].tap()
        XCTAssertTrue(a.waitForNonExistence(timeout: 3))
        var after = try await status()
        for _ in 0..<25 where after["gamepad_watching"] as? Bool != false {
            try await Task.sleep(for: .milliseconds(50))
            after = try await status()
        }
        let raw = try XCTUnwrap(after["gamepad_reports"] as? [Any]).dropFirst(start)
        let reports = raw.compactMap { $0 as? [String:Int] }
        XCTAssertTrue(raw.last is NSNull)
        XCTAssertTrue(reports.contains { $0["buttons"] == 4096 })
        XCTAssertTrue(reports.contains { ($0["lx"] ?? 0) > 10000 })
        XCTAssertFalse(reports.contains { ($0["buttons"] ?? 0) & 8192 != 0 || ($0["ly"] ?? 0) == 18000 })
        XCTAssertEqual(reports.last?["buttons"], 0)
        XCTAssertEqual(reports.last?["lx"], 0)
        XCTAssertEqual(after["gamepad_watching"] as? Bool, false)
        XCTAssertEqual(before["inputs"] as? Int, after["inputs"] as? Int)
        XCUIDevice.shared.orientation = .portrait
        func selectRoute(_ name: String) {
            showControls(app)
            app.buttons["sessionMenu"].tap()
            XCTAssertTrue(list.waitForExistence(timeout: 5))
            let toggle = app.switches["gameMode"]
            scrollTo(toggle)
            if toggle.value as? String == "0" {
                toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            }
            let picker = app.buttons["gamepadRoute"]
            scrollTo(picker)
            picker.tap()
            app.buttons[name].tap()
            app.buttons["Done"].tap()
            XCTAssertTrue(a.waitForExistence(timeout: 5))
        }
        selectRoute("Keyboard mapping")
        XCTAssertEqual(a.label, "Space")
        a.tap()
        let mapped = try await status()
        let keys = try XCTUnwrap(mapped["keys"] as? [[String:Any]]).suffix(2)
        XCTAssertEqual(keys.compactMap { $0["code"] as? Int }, [49, 49])
        XCTAssertEqual(keys.compactMap { $0["down"] as? Bool }, [true, false])
        selectRoute("Receive only")
        XCTAssertFalse(app.buttons["remoteKeyboard"].exists)
        await fulfillment(of: [expectation(for: NSPredicate { _, _ in b.value as? String == "Computer" }, evaluatedWith: b)], timeout: 5)
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        let monitored = try await status()
        XCTAssertEqual(monitored["gamepad_watching"] as? Bool, true)
        XCTAssertEqual(monitored["inputs"] as? Int, mapped["inputs"] as? Int)
        XCTAssertEqual((monitored["gamepad_reports"] as? [Any])?.count, start + raw.count)
        app.buttons["exitGameMode"].tap()
        showControls(app)
        app.buttons["disconnectButton"].tap()
    }

    func testAutomaticKeyboardFollowsRemoteFocus() async throws {
        let url = URL(string: "http://127.0.0.1:48690")!
        guard let (data, _) = try? await URLSession.shared.data(from: url),
              let fixture = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              fixture["auth_mode"] as? String == "none", fixture["text_focus"] as? Bool == true else {
            throw XCTSkip("Start mobile_fixture with REMOVENT_FIXTURE_AUTH=none and REMOVENT_FIXTURE_TEXT_FOCUS=1")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)",
                               "-AppleLocale", "en_US", "-touchMode", "direct"]
        app.launch()
        app.buttons["Settings"].tap()
        let auto = app.switches["automaticRemoteKeyboard"]
        let follow = app.switches["keepRemoteInputVisible"]
        func setSwitch(_ control: XCUIElement, _ enabled: Bool, line: UInt = #line) {
            let menu = app.collectionViews["sessionActionsList"]
            let list = menu.exists ? menu : app.collectionViews["settingsList"]
            for _ in 0..<4 {
                if control.exists && control.isHittable && control.frame.midY < list.frame.maxY - 8 { break }
                let start = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.76))
                start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -105)),
                            withVelocity: .slow, thenHoldForDuration: 0.1)
            }
            XCTAssertTrue(control.isHittable, line: line)
            let value = enabled ? "1" : "0"
            if control.value as? String != value {
                control.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            }
            XCTAssertEqual(control.value as? String, value, line: line)
        }
        func focusQueryCount() async throws -> Int {
            let (data, _) = try await URLSession.shared.data(from: url)
            let status = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            return try XCTUnwrap(status["focus_queries"] as? Int)
        }
        setSwitch(auto, true)
        setSwitch(follow, true)
        capture(app, "Automatic keyboard preference")
        openConnectionAfterSettings(app, doneTitle: "Done")
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:48689")
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout: 8))
        trust.tap()
        let canvas = app.otherElements["remoteCanvas"]
        let picture = canvas.images["remotePicture"]
        XCTAssertTrue(picture.waitForExistence(timeout: 15))
        XCUIDevice.shared.orientation = .landscapeLeft
        let keyboard = app.keyboards.firstMatch
        let viewport = canvas.scrollViews["remoteViewport"]
        func assertFieldVisible(at y: CGFloat, line: UInt = #line) {
            let frame = picture.frame
            let field = CGRect(x: frame.minX + 0.34 * frame.width, y: frame.minY + (y - 0.036) * frame.height,
                               width: frame.width * 0.32, height: frame.height * 0.072)
            XCTAssertTrue(viewport.frame.insetBy(dx: -1, dy: -1).contains(field),
                          "Field \(field) must fit in \(viewport.frame)", line: line)
            XCTAssertLessThan(viewport.frame.maxY, app.buttons["remoteKeyboard"].frame.minY, line: line)
            XCTAssertLessThanOrEqual(app.buttons["remoteKeyboard"].frame.maxY, keyboard.frame.minY, line: line)
        }
        let reveal = app.buttons["showSessionControls"]
        XCTAssertTrue(reveal.waitForExistence(timeout: 8))
        let original = picture.frame
        picture.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        assertFieldVisible(at: 0.8)
        capture(app, "Remote bottom field with automatic keyboard")
        let tab = app.buttons["Tab"]
        if !tab.isHittable { app.scrollViews["remoteKeys"].swipeLeft() }
        tab.tap()
        await fulfillment(of: [expectation(for: NSPredicate { _, _ in
            picture.frame.midY > viewport.frame.midY
        }, evaluatedWith: picture)], timeout: 5)
        assertFieldVisible(at: 0.2)
        capture(app, "Remote focus moved via Tab")
        // A manual dismissal wins until another field selection.
        let toggle = app.buttons["remoteKeyboard"]
        toggle.tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertFalse(keyboard.exists)
        XCTAssertEqual(picture.frame.midY, original.midY, accuracy: 1)
        // Selecting another field with Tab also ends the manual dismissal.
        if !tab.isHittable { app.scrollViews["remoteKeys"].swipeLeft() }
        tab.tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        assertFieldVisible(at: 0.8)
        toggle.tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
        app.buttons["hideSessionControls"].tap()
        picture.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        assertFieldVisible(at: 0.8)
        viewport.coordinate(withNormalizedOffset: CGVector(dx: 0.28, dy: 0.5)).tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
        XCTAssertEqual(picture.frame.midY, original.midY, accuracy: 1)
        showControls(app)
        app.buttons["sessionMenu"].tap()
        XCTAssertEqual(auto.value as? String, "1")
        setSwitch(auto, false)
        app.buttons["Done"].tap()
        app.buttons["hideSessionControls"].tap()
        picture.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).tap()
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertFalse(keyboard.exists)
        let beforeManual = try await focusQueryCount()
        toggle.tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        assertFieldVisible(at: 0.8)
        let whileManual = try await focusQueryCount()
        XCTAssertGreaterThan(whileManual, beforeManual)

        // With both switches off, manual typing leaves the desktop stationary
        // and does not read focus from the remote computer.
        app.buttons["sessionMenu"].tap()
        setSwitch(follow, false)
        app.buttons["Done"].tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        let beforeIdle = try await focusQueryCount()
        try await Task.sleep(for: .milliseconds(700))
        let afterIdle = try await focusQueryCount()
        XCTAssertEqual(beforeIdle, afterIdle)
        XCTAssertEqual(picture.frame.midY, original.midY, accuracy: 1)
        XCTAssertEqual(picture.frame.height, original.height, accuracy: 1)
        toggle.tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))

        // Re-enable automatic presentation alone while the field is focused.
        showControls(app)
        app.buttons["sessionMenu"].tap()
        setSwitch(auto, true)
        app.buttons["Done"].tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertEqual(picture.frame.midY, original.midY, accuracy: 1)
        XCTAssertEqual(picture.frame.height, original.height, accuracy: 1)
        app.buttons["sessionMenu"].tap()
        setSwitch(auto, false)
        setSwitch(follow, true)
        app.buttons["Done"].tap()
        XCTAssertTrue(app.buttons["disconnectButton"].waitForExistence(timeout: 3))
        XCTAssertFalse(keyboard.exists, "Turning off automatic mode must not pin the keyboard open")
        showControls(app)
        app.buttons["disconnectButton"].tap()
    }

    func testRVPVideoAndInput() async throws {
        try await rvpVideoAndInput()
    }

    func testRVPVideoAndInputAtMaximumDynamicType() async throws {
        try await rvpVideoAndInput(contentSize: "UICTContentSizeCategoryAccessibilityXXXL")
    }

    private func rvpVideoAndInput(contentSize: String? = nil) async throws {
        // Start `cargo run -p removent-host --example mobile_fixture` first.
        let url = URL(string:"http://127.0.0.1:48690")!
        guard let (data,_) = try? await URLSession.shared.data(from:url),
            let initial = try JSONSerialization.jsonObject(with:data) as? [String:Any] else {
            throw XCTSkip("Synthetic RVP fixture is not running")
        }
        let before = initial["inputs"] as? Int ?? 0
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launchArguments += ["-touchMode", "direct"]
        if let contentSize { app.launchArguments += ["-UIPreferredContentSizeCategoryName", contentSize] }
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        XCTAssertTrue(host.waitForExistence(timeout:5)); host.tap(); host.typeText("127.0.0.1")
        if contentSize != nil, app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        let port = app.textFields["connectionPort"]
        if contentSize != nil {
            let form = app.collectionViews.containing(.textField, identifier: "connectionPort").firstMatch
            // A partly visible field can be hittable while the trailing tap
            // point is covered by the navigation bar or fixed Connect footer.
            for _ in 0..<8 {
                let top = app.navigationBars["Connection"].frame.maxY + 16
                let bottom = app.buttons["connectButton"].frame.minY - 16
                let field = port.frame
                if field.minY >= top && field.maxY <= bottom { break }
                let delta = min(100, max(-100, (top + bottom) / 2 - field.midY))
                let start = form.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: delta)))
            }
        }
        port.coordinate(withNormalizedOffset: CGVector(dx: 0.98, dy: contentSize == nil ? 0.5 : 0.85)).tap()
        port.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue,count:5) + "48689")
        XCTAssertEqual(port.value as? String, "48689")
        if contentSize != nil {
            if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
            for _ in 0..<5 where !app.buttons["connectButton"].isHittable { app.swipeUp() }
        }
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout: 8)); trust.tap()
        let pinField = app.textFields["pairingPIN"]
        if initial["auth_mode"] as? String == "pairing_code" {
            XCTAssertTrue(pinField.waitForExistence(timeout:12))
            let submit = app.buttons["pairingConnect"]
            let keyboard = app.keyboards.firstMatch
            XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
            XCTAssertTrue(pinField.isHittable)
            XCTAssertLessThanOrEqual(pinField.frame.maxY, submit.frame.minY)
            XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY)
            XCTAssertFalse(submit.isEnabled)
            capture(app, "Pairing before entering a code")
            let (data,_) = try await URLSession.shared.data(from:url)
            let status = try JSONSerialization.jsonObject(with:data) as! [String:Any]
            let pin = try XCTUnwrap(status["pin"] as? String)
            XCTAssertEqual(pin.count, 6)
            pinField.typeText(pin)
            XCTAssertTrue(submit.isHittable)
            submit.tap()
        }
        let status = app.staticTexts["sessionStatus"]
        let connected = NSPredicate(format:"label == %@", "Connected")
        await fulfillment(of:[expectation(for:connected,evaluatedWith:status)],timeout:20)
        let canvas = app.otherElements["remoteCanvas"]
        let frames = NSPredicate { _,_ in (Int(canvas.value as? String ?? "0") ?? 0) > 5 }
        await fulfillment(of:[expectation(for:frames,evaluatedWith:canvas)],timeout:15)
        canvas.coordinate(withNormalizedOffset:CGVector(dx:0.5,dy:0.5)).tap()
        showControls(app)
        app.buttons["Esc"].tap()
        app.buttons["remoteKeyboard"].tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        app.keys["t"].tap()
        let (letterData, _) = try await URLSession.shared.data(from: url)
        let letterStatus = try JSONSerialization.jsonObject(with: letterData) as! [String: Any]
        XCTAssertEqual(letterStatus["typed_text"] as? String, (initial["typed_text"] as? String ?? "") + "t", "The first letter reaches the host before any word is committed")
        for letter in ["e", "s", "t"] { app.keys[letter].tap() }
        app.keyboards.firstMatch.buttons["Return"].tap()
        app.buttons["remoteKeyboard"].tap()
        let capture = XCTAttachment(screenshot:XCUIScreen.main.screenshot()); capture.name = "RVP mobile connected"
        capture.lifetime = .keepAlways; add(capture)
        try await Task.sleep(for:.milliseconds(300))
        let (finalData,_) = try await URLSession.shared.data(from:url)
        let final = try JSONSerialization.jsonObject(with:finalData) as! [String:Any]
        XCTAssertGreaterThanOrEqual(final["inputs"] as? Int ?? 0, before + 8)
        XCTAssertEqual(final["typed_text"] as? String, (initial["typed_text"] as? String ?? "") + "test")
        XCUIDevice.shared.press(.home)
        app.activate()
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 20)
        await fulfillment(of: [expectation(for: frames, evaluatedWith: canvas)], timeout: 15)
        XCUIDevice.shared.orientation = .landscapeLeft
        try await Task.sleep(for: .seconds(1))
        let fullFrame = canvas.frame
        XCTAssertEqual(fullFrame.width, app.frame.width, accuracy: 1)
        XCTAssertEqual(fullFrame.height, app.frame.height, accuracy: 1)
        self.capture(app, "RVP landscape after reconnect")
        let reveal = app.buttons["showSessionControls"]
        XCTAssertTrue(reveal.waitForExistence(timeout: 6), "Session controls fade after idle")
        XCTAssertTrue(app.buttons["remoteKeyboard"].isHittable)
        let picture = canvas.images["remotePicture"]
        zoomIn(on: picture)
        let zoomedFrame = picture.frame
        // A field below the center would otherwise disappear behind the keyboard.
        let field = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.74))
        field.tap()
        if reveal.exists { reveal.tap() }
        XCTAssertLessThan(app.buttons["remoteKeyboard"].frame.width, 80, "Keyboard accessibility target must cover its own button")
        XCTAssertGreaterThan(app.buttons["remoteKeyboard"].frame.minX, app.frame.midX, "Keyboard toggle must be placed on the right side")
        let fn = app.buttons["remoteFnKeys"]
        assertMinimumTouchLength(fn.frame.width)
        assertMinimumTouchLength(fn.frame.height)
        fn.coordinate(withNormalizedOffset: CGVector(dx: 0.08, dy: 0.08)).tap()
        XCTAssertTrue(app.buttons["F1"].waitForExistence(timeout: 5))
        app.buttons["F1"].tap()
        app.buttons["remoteFnKeys"].tap()
        app.buttons["remoteKeyboard"].tap()
        let systemKeyboard = app.keyboards.firstMatch
        XCTAssertTrue(systemKeyboard.waitForExistence(timeout: 5))
        XCTAssertEqual(canvas.frame, fullFrame)
        let visible = canvas.scrollViews["remoteViewport"].frame
        XCTAssertGreaterThan(visible.height, fullFrame.height * 0.27)
        XCTAssertLessThan(visible.maxY, app.buttons["remoteKeyboard"].frame.minY)
        XCTAssertLessThan(visible.maxY, field.screenPoint.y)
        XCTAssertGreaterThanOrEqual(systemKeyboard.frame.minY, visible.maxY)
        XCTAssertNotEqual(picture.frame.origin, zoomedFrame.origin)

        app.keys["q"].tap()
        app.buttons["Control"].tap()
        app.keys["q"].tap()
        app.buttons["Control"].tap()
        self.capture(app, "RVP landscape typing viewport")
        app.buttons["remoteKeyboard"].tap()
        XCTAssertTrue(systemKeyboard.waitForNonExistence(timeout: 5))
        XCTAssertEqual(canvas.frame, fullFrame)
        XCTAssertEqual(picture.frame.width, zoomedFrame.width, accuracy: 1)
        XCTAssertEqual(picture.frame.height, zoomedFrame.height, accuracy: 1)
        XCTAssertEqual(picture.frame.midX, zoomedFrame.midX, accuracy: 1)
        XCTAssertEqual(picture.frame.midY, zoomedFrame.midY, accuracy: 1)
        // Keyboard dismissal can take longer than the idle timeout on iPad.
        // Reveal the controls through the same affordance used by a person.
        if app.buttons["showSessionControls"].exists { app.buttons["showSessionControls"].tap() }
        XCTAssertTrue(app.buttons["remoteKeyboard"].isHittable)
        app.buttons["remoteKeyboard"].tap()
        XCTAssertTrue(systemKeyboard.waitForExistence(timeout: 5))
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(systemKeyboard.waitForExistence(timeout: 5))
        XCTAssertEqual(canvas.frame.width, app.frame.width, accuracy: 1)
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(systemKeyboard.waitForExistence(timeout: 5))
        XCTAssertEqual(canvas.frame, fullFrame, "Rotation with the keyboard open must use the current window")
        let menu = app.buttons["sessionMenu"]
        XCTAssertTrue(menu.isHittable)
        XCTAssertLessThan(menu.frame.maxY, systemKeyboard.frame.minY)
        menu.tap()
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap()
        XCTAssertTrue(systemKeyboard.waitForExistence(timeout: 5), "Closing actions must restore the system keyboard")
        app.buttons["sessionMenu"].tap()
        let gestureAction = app.buttons["Touch gestures"]
        let actionList = app.collectionViews["sessionActionsList"]
        XCTAssertTrue(actionList.waitForExistence(timeout: 5))
        try await Task.sleep(for: .seconds(5))
        for _ in 0..<5 where !gestureAction.exists || !gestureAction.isHittable { actionList.swipeUp() }
        self.capture(app, "Session actions after keyboard focus released")
        XCTAssertTrue(gestureAction.isHittable, "The menu must stay usable past the fade timeout while the keyboard was shown")
        gestureAction.tap()
        XCTAssertTrue(app.staticTexts["Click"].waitForExistence(timeout: 5), "The gesture guide opens within session actions")
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 5))
        XCTAssertTrue(systemKeyboard.waitForNonExistence(timeout: 5))
        XCUIDevice.shared.press(.home)
        app.activate()
        if app.buttons["Done"].exists { app.buttons["Done"].tap() }
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 20)
        XCUIDevice.shared.orientation = .portrait
        canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        showControls(app)
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout:5))
    }

    func testUnattendedAuthenticationVideoAndInput() async throws {
        try await authentication(relay: false)
    }

    func testRelayUnattendedAuthenticationVideoAndInput() async throws {
        try await authentication(relay: true)
    }

    func testRelayPairingVideoAndInput() async throws {
        try await authentication(relay: true)
    }

    private func authentication(relay: Bool) async throws {
        let url = URL(string: "http://127.0.0.1:48690")!
        guard let (data, _) = try? await URLSession.shared.data(from: url),
              let initial = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let mode = initial["auth_mode"] as? String, ["pairing_code", "password", "otp", "none"].contains(mode) else {
            throw XCTSkip("Start mobile_fixture with a supported REMOVENT_FIXTURE_AUTH mode")
        }
        if relay && initial["relay"] as? Bool != true { throw XCTSkip("Start mobile_fixture with REMOVENT_FIXTURE_RELAY=1") }
        let before = initial["inputs"] as? Int ?? 0
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        XCTAssertTrue(host.waitForExistence(timeout: 5)); host.tap(); host.typeText(relay ? "office" : "127.0.0.1")
        if relay {
            app.buttons["dismissKeyboard"].tap()
            app.switches["useRelay"].coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            let endpoint = app.textFields["relayEndpoint"]
            for _ in 0..<4 where !endpoint.isHittable { app.swipeUp() }
            endpoint.tap(); endpoint.typeText("removent://127.0.0.1:48691")
            app.buttons["dismissKeyboard"].tap()
            let transport = app.buttons["relayTransport"]
            for _ in 0..<4 where !transport.isHittable { app.swipeUp() }
            transport.tap(); app.buttons["VPS / QUIC"].tap()
            let password = app.secureTextFields["connectionPassword"]
            for _ in 0..<4 where !password.isHittable { app.swipeUp() }
            password.tap(); password.typeText(String(repeating: "22", count: 32))
            app.buttons["dismissKeyboard"].tap()
        } else {
            let port = app.textFields["connectionPort"]
            port.coordinate(withNormalizedOffset: CGVector(dx: 0.98, dy: 0.5)).tap()
            port.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 5) + "48689")
        }
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        if relay {
            XCTAssertTrue(app.alerts.staticTexts["Trust this relay?"].waitForExistence(timeout: 10))
            trust.tap()
            XCTAssertTrue(app.alerts.staticTexts["Trust this computer?"].waitForExistence(timeout: 10))
        }
        XCTAssertTrue(trust.waitForExistence(timeout: 8)); trust.tap()
        if mode == "pairing_code" {
            let field = app.textFields["pairingPIN"]
            XCTAssertTrue(field.waitForExistence(timeout: 10))
            let (data, _) = try await URLSession.shared.data(from: url)
            let fixture = try JSONSerialization.jsonObject(with: data) as! [String: Any]
            field.tap(); field.typeText(try XCTUnwrap(fixture["pin"] as? String))
            app.buttons["Connect"].tap()
        } else if mode == "password" {
            let field = app.secureTextFields["authenticationPassword"]
            XCTAssertTrue(field.waitForExistence(timeout: 10)); field.tap(); field.typeText("fixture-password")
            self.capture(app, "Password authentication prompt")
            field.typeText("\n")
        } else if mode == "otp" {
            let field = app.textFields["authenticationOTP"]
            XCTAssertTrue(field.waitForExistence(timeout: 10))
            let (data, _) = try await URLSession.shared.data(from: url)
            let status = try JSONSerialization.jsonObject(with: data) as! [String: Any]
            XCTAssertTrue(app.staticTexts["otpAutofillHint"].exists)
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "OTP must focus automatically so AutoFill can offer codes")
            field.tap(); field.typeText(try XCTUnwrap(status["otp"] as? String))
            self.capture(app, "OTP authentication prompt")
            app.buttons["Connect"].tap()
        }
        let status = app.staticTexts["sessionStatus"]
        await fulfillment(of: [expectation(for: NSPredicate(format: "label == %@", "Connected"), evaluatedWith: status)], timeout: 20)
        let canvas = app.otherElements["remoteCanvas"]
        await fulfillment(of: [expectation(for: NSPredicate { _, _ in (Int(canvas.value as? String ?? "0") ?? 0) > 5 }, evaluatedWith: canvas)], timeout: 15)
        XCTAssertFalse(app.secureTextFields["authenticationPassword"].exists)
        XCTAssertFalse(app.textFields["pairingPIN"].exists)
        if initial["mobile_host"] as? Bool == true {
            try await verifyNativeTouch(app, canvas: canvas, statusURL: url)
        }
        canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        showControls(app)
        app.buttons["Esc"].tap()
        try await Task.sleep(for: .milliseconds(300))
        let (finalData, _) = try await URLSession.shared.data(from: url)
        let final = try JSONSerialization.jsonObject(with: finalData) as! [String: Any]
        XCTAssertGreaterThan(final["inputs"] as? Int ?? 0, before)
        self.capture(app, "\(mode) connected through \(relay ? "relay" : "direct connection")")
        app.buttons["disconnectButton"].tap()
    }

    private func verifyNativeTouch(_ app: XCUIApplication, canvas: XCUIElement, statusURL: URL) async throws {
        let picture = canvas.images["remotePicture"]
        let fittedFrame = picture.frame
        picture.tap()
        let (tapData, _) = try await URLSession.shared.data(from: statusURL)
        let tap = try XCTUnwrap(JSONSerialization.jsonObject(with: tapData) as? [String: Any])
        let events = try XCTUnwrap(tap["touches"] as? [[String: Any]])
        XCTAssertEqual(events.suffix(2).compactMap { $0["phase"] as? String }, ["down", "up"])
        let point = try XCTUnwrap((events.last?["points"] as? [[String: Int]])?.first)
        XCTAssertEqual(point["x_norm"] ?? 0, 32768, accuracy: 512)
        XCTAssertEqual(point["y_norm"] ?? 0, 32768, accuracy: 512)
        picture.pinch(withScale: 1.5, velocity: 2)
        XCTAssertEqual(picture.frame, fittedFrame)
        showControls(app)
        let home = app.buttons["mobileAction_home"]
        assertMinimumTouchLength(home.frame.height)
        home.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.1)).tap()
        let (gestureData, _) = try await URLSession.shared.data(from: statusURL)
        let result = try XCTUnwrap(JSONSerialization.jsonObject(with: gestureData) as? [String: Any])
        let touches = try XCTUnwrap(result["touches"] as? [[String: Any]])
        XCTAssertTrue(touches.dropFirst(events.count).contains { ($0["points"] as? [[String: Int]])?.count == 2 })
        XCTAssertEqual((result["system_actions"] as? [String])?.last, "home")
        app.buttons["sessionMenu"].tap()
        app.buttons["Touch gestures"].tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Tap, swipe or pinch'")).firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Right-click"].exists)
        capture(app, "Native touch gesture guide")
        app.buttons["Done"].tap()
        XCUIDevice.shared.orientation = .landscapeLeft
        let reveal = app.buttons["showSessionControls"]
        if !reveal.exists { app.buttons["hideSessionControls"].tap() }
        XCTAssertTrue(reveal.waitForExistence(timeout: 5))
        let landscape = picture.frame
        picture.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.82)).tap()
        app.buttons["remoteKeyboard"].tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        let moved = picture.frame
        XCTAssertEqual(moved.height, landscape.height, accuracy: 1)
        let target = CGPoint(x: moved.midX, y: moved.minY + 0.82 * moved.height)
        XCTAssertTrue(canvas.scrollViews["remoteViewport"].frame.contains(target))
        app.buttons["remoteKeyboard"].tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        XCUIDevice.shared.orientation = .portrait
    }

    func testInvalidPortKeepsFormOpen() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        XCTAssertFalse(app.buttons["connectButton"].isEnabled)
        let host = app.textFields["connectionHost"]; host.tap(); host.typeText("127.0.0.1")
        let port = app.textFields["connectionPort"]
        port.coordinate(withNormalizedOffset: CGVector(dx: 0.98, dy: 0.5)).tap()
        port.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 5) + "0")
        XCTAssertEqual(port.value as? String, "0")
        app.buttons["connectButton"].tap()
        XCTAssertTrue(app.staticTexts["connectionError"].waitForExistence(timeout: 3))
        XCTAssertTrue(host.exists)
        XCTAssertFalse(app.buttons["disconnectButton"].exists)
        app.buttons["Cancel"].tap()
    }

    func testReselectingInputModeClosesMenu() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.buttons["Settings"].tap()
        let picker = app.buttons["touchModePicker"]
        let current = picker.label.contains("Trackpad") || picker.value as? String == "Trackpad" ? "Trackpad" : "Direct touch"
        picker.tap()
        app.buttons[current].tap()
        openConnectionAfterSettings(app, doneTitle: "Done")
    }

    func testCoreScreenAccessibility() throws {
        let app = XCUIApplication()
        let arguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        let checks: XCUIAccessibilityAuditType = [.hitRegion, .sufficientElementDescription, .textClipped, .trait]
        for (mode, title) in [("direct", "Direct touch"), ("trackpad", "Trackpad")] {
            app.launchArguments = arguments + ["-touchMode", mode]
            app.launch()
            if mode == "direct" { try app.performAccessibilityAudit(for: checks) }
            app.buttons["Settings"].tap()
            XCTAssertEqual(app.buttons["touchModePicker"].value as? String, title)
            try app.performAccessibilityAudit(for: checks)
        }
        openConnectionAfterSettings(app, doneTitle: "Done")
        try app.performAccessibilityAudit(for: checks)
    }

    func testLayoutsAndDynamicType() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        capture(app, "Home portrait")
        let welcome = app.cells.containing(.button, identifier: "emptyAddConnection").firstMatch
        XCTAssertTrue(welcome.waitForExistence(timeout: 5))
        // Empty content must leave Nearby visible; it must not expand like a full-screen placeholder.
        XCTAssertLessThan(welcome.frame.height, app.frame.height * 0.35)
        XCTAssertTrue(app.staticTexts["Nearby computers"].isHittable)
        let add = app.buttons["emptyAddConnection"]
        XCTAssertTrue(add.isHittable)
        assertMinimumTouchLength(add.frame.height)
        app.buttons["Settings"].tap()
        capture(app, "Settings portrait")
        openConnectionAfterSettings(app, doneTitle: "Done")
        capture(app, "Connection portrait")
        let standardFieldHeight = app.textFields["connectionHost"].frame.height
        XCUIDevice.shared.orientation = .landscapeLeft
        Thread.sleep(forTimeInterval: 1)
        capture(app, "Connection landscape")
        XCTAssertTrue(app.buttons["Cancel"].isHittable)
        XCUIDevice.shared.orientation = .portrait
        Thread.sleep(forTimeInterval: 1)
        app.terminate()
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        app.launch(); app.buttons["addConnection"].tap()
        capture(app, "Connection accessibility text")
        XCTAssertGreaterThan(app.textFields["connectionHost"].frame.height, standardFieldHeight * 1.25)
        XCTAssertTrue(app.buttons["Cancel"].isHittable)
        XCTAssertTrue(app.buttons["connectButton"].exists)
        app.buttons["Cancel"].tap()
        app.buttons["Settings"].tap()
        let inputMode = app.buttons["touchModePicker"]
        // A few pixels of the row at the edge can be "hittable" while the tap lands outside the sheet.
        for _ in 0..<5 {
            if inputMode.isHittable, inputMode.frame.maxY < app.frame.maxY - 16 { break }
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -140)))
        }
        XCTAssertTrue(inputMode.isHittable)
        inputMode.tap()
        app.buttons["Direct touch"].tap()
        XCTAssertTrue(app.navigationBars.buttons["Done"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertEqual(inputMode.value as? String, "Direct touch")
        capture(app, "Input mode at largest text size")
        app.terminate()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchArguments += ["-AppleInterfaceStyle", "Dark"]
        app.launch()
        capture(app, "Home Chinese")
        app.buttons["设置"].tap()
        capture(app, "Settings Chinese")
        app.buttons["touchModePicker"].tap()
        app.buttons["触控板"].tap()
        XCTAssertTrue(app.buttons["touchModePicker"].label.contains("触控板") || app.buttons["touchModePicker"].value as? String == "触控板")
        openConnectionAfterSettings(app, doneTitle: "完成")
        capture(app, "Connection Chinese")
        XCTAssertTrue(app.buttons["取消"].isHittable)
    }

    private func openConnectionAfterSettings(_ app: XCUIApplication, doneTitle: String) {
        let done = app.navigationBars.buttons[doneTitle]
        guard done.wait(for: \.isHittable, toEqual: true, timeout: 5) else {
            capture(app, "Settings after selecting input mode")
            XCTFail("The Settings toolbar remained unavailable")
            return
        }
        done.tap()
        XCTAssertTrue(done.waitForNonExistence(timeout: 5))
        let addConnection = app.buttons["addConnection"]
        XCTAssertTrue(addConnection.wait(for: \.isHittable, toEqual: true, timeout: 5))
        addConnection.tap()
        XCTAssertTrue(app.textFields["connectionHost"].waitForExistence(timeout: 5))
    }

    func testConnectionFormKeyboardKeepsConnectButtonAlignedAndUnobstructed() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        let connect = app.buttons["connectButton"]
        let dismiss = app.buttons["dismissKeyboard"]
        XCTAssertTrue(host.waitForExistence(timeout: 5))
        XCTAssertTrue(connect.waitForExistence(timeout: 5))
        XCTAssertFalse(dismiss.exists)
        let initialConnectFrame = connect.frame

        func assertAlignedWithKeyboard() {
            XCTAssertTrue(dismiss.waitForExistence(timeout: 5))
            XCTAssertTrue(connect.isHittable)
            XCTAssertTrue(dismiss.isHittable)
            let connectFrame = connect.frame
            let dismissFrame = dismiss.frame
            assertMinimumTouchLength(connectFrame.height)
            assertMinimumTouchLength(dismissFrame.width)
            assertMinimumTouchLength(dismissFrame.height)
            XCTAssertEqual(connectFrame.midY, dismissFrame.midY, accuracy: 4, "Connect and dismiss buttons must align on one row")
            XCTAssertTrue(connectFrame.intersection(dismissFrame).isEmpty, "Dismiss button must not overlap Connect button")
            XCTAssertLessThan(connectFrame.maxX, dismissFrame.minX, "Dismiss button must sit to the right of Connect")
            let keyboard = app.keyboards.firstMatch
            if keyboard.exists && keyboard.frame.minY < app.frame.maxY - 20 {
                XCTAssertLessThanOrEqual(connectFrame.maxY, keyboard.frame.minY + 1, "Connect button must stay above the keyboard")
                XCTAssertLessThanOrEqual(dismissFrame.maxY, keyboard.frame.minY + 1, "Dismiss button must stay above the keyboard")
            }
        }

        host.tap()
        assertAlignedWithKeyboard()
        host.typeText("192.168.1.10")
        let port = app.textFields["connectionPort"]
        if port.isHittable {
            port.tap()
            assertAlignedWithKeyboard()
        }
        capture(app, "Connection form with keyboard open")
        dismiss.tap()
        XCTAssertTrue(dismiss.waitForNonExistence(timeout: 5))
        XCTAssertEqual(connect.frame.width, initialConnectFrame.width, accuracy: 2)
        XCTAssertEqual(connect.frame.midY, initialConnectFrame.midY, accuracy: 2)
        app.buttons["取消"].tap()
    }

    private func showControls(_ app: XCUIApplication) {
        let reveal = app.buttons["showSessionControls"]
        if reveal.exists { reveal.tap() }
    }

    private func zoomIn(on picture: XCUIElement) {
        // XCTest can start its two contacts only 6 pt apart on iPad. Travel far
        // enough to distinguish a deliberate pinch from a stationary two-finger tap.
        let width = picture.frame.width
        picture.pinch(withScale: 4, velocity: 3)
        XCTAssertGreaterThan(picture.frame.width, width + 1)
    }

    private func capture(_ app: XCUIApplication, _ name: String) {
        let capture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        capture.name = name; capture.lifetime = .keepAlways; add(capture)
    }
}
