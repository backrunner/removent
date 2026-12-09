import XCTest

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
        XCTAssertTrue(app.staticTexts["The connection is encrypted, but the relay's identity is not verified."].exists)
        XCTAssertFalse(app.buttons["Advanced: certificate fingerprints"].exists)
        let password = app.secureTextFields["connectionPassword"]
        for _ in 0..<4 where !password.isHittable { app.swipeUp() }
        XCTAssertTrue(password.isHittable)
        XCTAssertTrue(app.staticTexts["Relay access password"].exists)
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
        let (data, _) = try await URLSession.shared.data(from: url)
        let initial = try JSONSerialization.jsonObject(with: data) as! [String:Any]
        let code = try XCTUnwrap(initial["invitation"] as? String)
        XCTAssertEqual(code.count, 12)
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
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts[code].exists, "One-time code must not appear as a saved destination")
        let destination = app.staticTexts.matching(NSPredicate(format: "label ENDSWITH %@", ":48689")).firstMatch
        XCTAssertTrue(destination.waitForExistence(timeout: 5), "Remembering the computer must save its resolved address")
        app.buttons.containing(.staticText, identifier: destination.label).firstMatch.tap()
        await fulfillment(of: [expectation(for: connected, evaluatedWith: status)], timeout: 20)
        XCTAssertFalse(app.textFields["pairingPIN"].exists)
        app.buttons["disconnectButton"].tap()
    }

    func testCloudSyncConfigurationAndOptOut() {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["Settings"].tap()
        app.buttons["cloudSettings"].tap()
        let toggle = app.switches["cloudSyncToggle"]
        for _ in 0..<4 where !toggle.isHittable { app.swipeUp() }
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        if toggle.value as? String == "1" { toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap() }
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@", "cloudSyncStatus", "iCloud is unavailable in this build")).firstMatch.waitForExistence(timeout: 8))
        let capture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        capture.name = "iCloud settings with configuration status"; capture.lifetime = .keepAlways; add(capture)
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@", "cloudSyncStatus", "Off")).firstMatch.waitForExistence(timeout: 5))
        app.navigationBars.buttons.element(boundBy: 0).tap()
        app.buttons["Done"].tap()
        XCTAssertTrue(app.buttons["addConnection"].waitForExistence(timeout: 5))
    }

    func testVNCVideoAndInput() async throws { try await compatibility("VNC", port:"5901") }

    private func compatibility(_ proto:String, port:String) async throws {
        let url = URL(string:"http://127.0.0.1:3392")!
        guard let (data,_) = try? await URLSession.shared.data(from:url),
            let initial = try JSONSerialization.jsonObject(with:data) as? [String:Any] else {
            throw XCTSkip("Synthetic compatibility fixtures are not running")
        }
        let before = initial[proto.lowercased()] as? Int ?? 0
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.buttons["Settings"].tap()
        app.buttons["touchModePicker"].tap()
        app.buttons["Direct touch"].tap()
        app.buttons["Done"].tap()
        app.buttons["addConnection"].tap()
        app.buttons[proto].tap()
        app.switches["saveConnection"].coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        let host = app.textFields["connectionHost"]; host.tap(); host.typeText("127.0.0.1")
        let portField = app.textFields["connectionPort"]
        portField.coordinate(withNormalizedOffset: CGVector(dx: 0.98, dy: 0.5)).tap()
        portField.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue,count:4)+port)
        XCTAssertEqual(portField.value as? String, port)
        if proto == "RDP" {
            app.textFields["Username"].tap(); app.textFields["Username"].typeText("testuser")
            app.secureTextFields["Password"].tap(); app.secureTextFields["Password"].typeText("test-password")
            app.buttons["dismissKeyboard"].tap()
            app.swipeUp(); app.switches["allowUntrustedCertificate"].coordinate(withNormalizedOffset:CGVector(dx:0.9,dy:0.5)).tap()
            XCTAssertEqual(app.switches["allowUntrustedCertificate"].value as? String,"1")
        }
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        app.buttons["connectButton"].tap()
        let status = app.staticTexts["sessionStatus"]
        await fulfillment(of:[expectation(for:NSPredicate(format:"label == %@","Connected"),evaluatedWith:status)],timeout:35)
        let canvas = app.otherElements["remoteCanvas"]
        await fulfillment(of:[expectation(for:NSPredicate { _,_ in (Int(canvas.value as? String ?? "0") ?? 0)>3 },evaluatedWith:canvas)],timeout:15)
        if proto == "VNC" {
            let reveal = app.buttons["showSessionControls"]
            XCTAssertTrue(reveal.waitForExistence(timeout: 8))
            XCUIDevice.shared.orientation = .landscapeLeft
            reveal.tap()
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

            canvas.images["remotePicture"].pinch(withScale: 2, velocity: 2)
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
            let clicked = try await pointerEvents()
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
        try await Task.sleep(for:.milliseconds(300))
        let (finalData,_) = try await URLSession.shared.data(from:url)
        let final = try JSONSerialization.jsonObject(with:finalData) as! [String:Any]
        XCTAssertGreaterThan(final[proto.lowercased()] as? Int ?? 0,before)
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
        if pinField.waitForExistence(timeout:12) {
            let (data,_) = try await URLSession.shared.data(from:url)
            let status = try JSONSerialization.jsonObject(with:data) as! [String:Any]
            let pin = try XCTUnwrap(status["pin"] as? String)
            XCTAssertEqual(pin.count,6); pinField.tap(); pinField.typeText(pin); app.buttons["Connect"].tap()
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
        app.buttons["Return"].tap()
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
        XCTAssertFalse(app.buttons["remoteKeyboard"].isHittable)
        let picture = canvas.images["remotePicture"]
        let fittedFrame = picture.frame
        picture.pinch(withScale: 2, velocity: 2)
        let zoomedFrame = picture.frame
        XCTAssertTrue(zoomedFrame.width > fittedFrame.width + 1 || zoomedFrame.height > fittedFrame.height + 1, "Zoom should enlarge the visible picture from \(fittedFrame) to \(zoomedFrame)")
        // A field below the center would otherwise disappear behind the keyboard.
        let field = canvas.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.74))
        field.tap()
        if reveal.exists { reveal.tap() }
        XCTAssertLessThan(app.buttons["remoteKeyboard"].frame.width, 80, "Keyboard accessibility target must cover its own button")
        XCTAssertGreaterThan(app.buttons["remoteKeyboard"].frame.minX, app.frame.midX, "Keyboard toggle must be placed on the right side")
        app.buttons["remoteFnKeys"].tap()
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
        XCTAssertTrue(app.staticTexts["Click"].waitForExistence(timeout: 5), "Choosing gestures must present its sheet after the actions sheet closes")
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
            app.buttons["Connect"].tap()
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
        XCTAssertGreaterThanOrEqual(add.frame.height, 44)
        app.buttons["Settings"].tap()
        capture(app, "Settings portrait")
        app.buttons["Done"].tap()
        app.buttons["addConnection"].tap()
        capture(app, "Connection portrait")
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
        XCTAssertTrue(app.buttons["Cancel"].isHittable)
        XCTAssertTrue(app.buttons["connectButton"].exists)
        app.buttons["Cancel"].tap()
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
        app.buttons["完成"].tap()
        app.buttons["addConnection"].tap()
        capture(app, "Connection Chinese")
        XCTAssertTrue(app.buttons["取消"].isHittable)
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

    private func capture(_ app: XCUIApplication, _ name: String) {
        let capture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        capture.name = name; capture.lifetime = .keepAlways; add(capture)
    }
}
