import XCTest

@MainActor
final class ConnectionFlowTests: XCTestCase {
    private func launch(chinese: Bool = false, large: Bool = false) -> XCUIApplication {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", chinese ? "(zh-Hans)" : "(en)",
                               "-AppleLocale", chinese ? "zh_CN" : "en_US"]
        if large {
            app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        }
        app.launch()
        return app
    }

    private func capture(_ name: String) {
        let item = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        item.name = name
        item.lifetime = .keepAlways
        add(item)
    }

    private func saved(_ app: XCUIApplication) -> XCUIElementQuery {
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'savedConnection-'"))
    }

    private func disconnect(_ app: XCUIApplication) {
        let reveal = app.buttons["showSessionControls"]
        if reveal.exists { reveal.tap() }
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.otherElements["remoteCanvas"].waitForNonExistence(timeout: 5))
    }

    func testLowerRowsScaleAndRemainReachableAtLargestTextSize() {
        // Lazy rows can move below the visible part of a Form as type grows.
        // Measure each label after scrolling it into the viewport at both sizes.
        var regular: [String: CGFloat] = [:]
        for large in [false, true] {
            let app = launch(large: large)
            func measure(_ element: XCUIElement, _ name: String, control: XCUIElement? = nil) {
                let target = control ?? element
                for _ in 0..<6 {
                    if target.exists && target.isHittable { break }
                    let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
                    let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.39))
                    start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
                }
                XCTAssertTrue(target.isHittable, name)
                XCTAssertTrue(element.exists, name)
                let height = element.frame.height
                if large {
                    guard let baseline = regular[name] else { return XCTFail("Missing measurement for \(name)") }
                    XCTAssertGreaterThan(height, baseline * 1.15, name)
                } else {
                    XCTAssertGreaterThan(height, 0, name)
                    regular[name] = height
                }
            }
            measure(app.staticTexts["Nearby computers"], "Nearby heading")
            measure(app.staticTexts["No computers found"], "Empty discovery")
            measure(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Keep your computer'")).firstMatch, "Discovery help")
            if large {
                app.swipeUp()
                capture("Discovery help at largest text size")
            }
            app.buttons["Settings"].tap()
            measure(app.staticTexts["Text clipboard"], "Clipboard")
            measure(app.staticTexts["Audio and clipboard changes apply to the next connection."], "Settings help")
            measure(app.staticTexts["iCloud"], "iCloud")
            if large { capture("Settings below the fold at largest text size") }
            app.navigationBars.buttons["Done"].tap()
            app.buttons["addConnection"].tap()
            measure(app.textFields["connectionName"], "Name")
            measure(app.staticTexts["Quality ceiling"], "Quality", control: app.buttons["videoQuality"])
            measure(app.staticTexts["Connect through relay"], "Relay", control: app.switches["useRelay"])
            measure(app.staticTexts["Save on connect"], "Save on connect", control: app.switches["saveConnection"])
            if large {
                app.swipeUp()
                XCTAssertLessThanOrEqual(app.staticTexts["Save on connect"].frame.maxY, app.buttons["connectButton"].frame.minY)
                capture("Connection options at largest text size")
            }
            app.terminate()
        }
    }

    func testChineseKeyboardPreferenceAtLargestTextSize() {
        let app = launch(chinese: true, large: true)
        app.buttons["设置"].tap()
        // A long device name can push both switches outside the lazy list.
        let list = app.collectionViews["settingsList"]
        XCTAssertTrue(list.waitForExistence(timeout: 5))
        for id in ["automaticRemoteKeyboard", "keepRemoteInputVisible"] {
            let control = app.switches[id]
            for _ in 0..<6 {
                if control.exists && control.isHittable && control.frame.maxY < list.frame.maxY - 16 { break }
                let start = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.72))
                start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -155)),
                            withVelocity: .slow, thenHoldForDuration: 0.15)
            }
            XCTAssertTrue(control.isHittable)
            XCTAssertGreaterThan(control.frame.height, 44)
            XCTAssertGreaterThanOrEqual(control.frame.minY, app.navigationBars["设置"].frame.maxY)
            XCTAssertLessThanOrEqual(control.frame.maxY, list.frame.maxY)
            capture("Chinese \(id) at largest text size")
        }
    }

    func testChineseCloudStatusExplainsUnavailableSyncAtLargestTextSize() {
        let app = launch(chinese: true, large: true)
        app.buttons["设置"].tap()
        let settings = app.buttons["cloudSettings"]
        for _ in 0..<8 {
            if settings.exists && settings.isHittable && settings.frame.maxY < app.frame.maxY - 16 { break }
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.63))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -190)))
        }
        settings.tap()
        let toggle = app.switches["cloudSyncToggle"]
        XCTAssertTrue(toggle.wait(for: \.isHittable, toEqual: true, timeout: 5))
        let change = toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5))
        change.tap()
        let detail = app.staticTexts["cloudSyncDetail"]
        XCTAssertTrue(detail.waitForExistence(timeout: 8))
        let badge = app.staticTexts["cloudSyncStatus"]
        XCTAssertTrue(badge.label.contains("不可用"))
        XCTAssertTrue(detail.label.contains("本机"))
        XCTAssertGreaterThanOrEqual(detail.frame.minY, badge.frame.maxY)
        XCTAssertFalse(app.buttons["cloudSyncNow"].exists)
        capture("Chinese sync status at largest text size")
        change.tap()
        XCTAssertTrue(detail.waitForNonExistence(timeout: 5))
    }

    func testNextReplacesDefaultPortAndCorrectsErrorInPlace() {
        let app = launch()
        app.buttons["emptyAddConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("mac.local\n")
        let port = app.textFields["connectionPort"]
        port.typeText("65536")
        XCTAssertEqual(port.value as? String, "65536")
        app.buttons["connectButton"].tap()
        let issue = app.staticTexts["connectionError"]
        XCTAssertTrue(issue.waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(issue.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture("Invalid port with keyboard")
        port.typeText(XCUIKeyboardKey.delete.rawValue + "5")
        XCTAssertEqual(port.value as? String, "65535")
        XCTAssertTrue(issue.waitForNonExistence(timeout: 3))
        app.buttons["saveConnectionButton"].tap()
        let row = saved(app).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertTrue(row.label.contains("mac.local:65535"))
    }

    func testFindEditAndClearSearchForSavedComputers() throws {
        let app = launch()
        for address in ["studio.local:48701", "[2001:db8::1]:48702"] {
            app.buttons["addConnection"].tap()
            let host = app.textFields["connectionHost"]
            host.tap()
            host.typeText(address)
            XCTAssertFalse(app.textFields["connectionPort"].exists)
            app.buttons["saveConnectionButton"].tap()
            XCTAssertTrue(app.buttons["saveConnectionButton"].waitForNonExistence(timeout: 5))
        }
        XCTAssertEqual(saved(app).count, 2)
        capture("Saved computers and search")
        try app.performAccessibilityAudit(for: [.hitRegion, .sufficientElementDescription, .trait])
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.wait(for: \.isHittable, toEqual: true, timeout: 5))
        search.tap()
        search.typeText("48702")
        XCTAssertEqual(saved(app).count, 1)
        XCTAssertTrue(saved(app).firstMatch.label.contains("[2001:db8::1]:48702"))
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'bookmarkActions-'")).firstMatch.tap()
        app.buttons["Edit"].tap()
        XCTAssertEqual(app.textFields["connectionHost"].value as? String, "2001:db8::1")
        XCTAssertEqual(app.textFields["connectionPort"].value as? String, "48702")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(search.wait(for: \.isHittable, toEqual: true, timeout: 5))
        search.tap()
        search.typeText("missing")
        let clear = app.buttons["clearComputerSearch"]
        XCTAssertTrue(clear.waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["No computers found"].exists)
        capture("Empty search")
        clear.tap()
        XCTAssertEqual(saved(app).count, 2)
    }

    func testInvalidRelayAddressAndSNIStayInTheChineseForm() {
        let app = launch(chinese: true)
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("studio")
        app.buttons["dismissKeyboard"].tap()
        app.switches["useRelay"].coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        app.buttons["saveConnectionButton"].tap()
        let issue = app.staticTexts["connectionError"]
        XCTAssertTrue(issue.waitForExistence(timeout: 5))
        XCTAssertTrue(issue.label.contains("中继地址"))
        let endpoint = app.textFields["relayEndpoint"]
        XCTAssertTrue(endpoint.isHittable)
        XCTAssertLessThanOrEqual(issue.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture("Relay address correction in Chinese")
        endpoint.typeText("removent://relay.example:443\n")
        XCTAssertTrue(issue.waitForNonExistence(timeout: 3))
        let sni = app.textFields["relayServerName"]
        sni.typeText("invalid:443")
        app.buttons["connectButton"].tap()
        XCTAssertTrue(issue.waitForExistence(timeout: 3))
        XCTAssertTrue(issue.label.contains("SNI"))
        XCTAssertFalse(issue.label.contains("connection.invalid"))
        XCTAssertTrue(sni.isHittable)
        XCTAssertLessThanOrEqual(issue.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture("SNI correction in Chinese")
        sni.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 4))
        XCTAssertTrue(issue.waitForNonExistence(timeout: 3))
        app.buttons["saveConnectionButton"].tap()
        XCTAssertTrue(saved(app).firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(saved(app).firstMatch.label.contains("中继"))
        capture("Saved relay and address in Chinese")
    }

    func testDuplicateNewFormKeepsTheOriginalAndOffersEditing() {
        let app = launch()
        let host = app.textFields["connectionHost"]
        let name = app.textFields["connectionName"]
        let save = app.buttons["saveConnectionButton"]
        app.buttons["addConnection"].tap()
        host.tap()
        host.typeText("studio.local:48703")
        name.tap()
        name.typeText("Studio")
        save.tap()
        let row = saved(app).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        let id = row.identifier
        app.buttons["addConnection"].tap()
        host.tap()
        host.typeText("removent://studio.local:48703")
        save.tap()
        let edit = app.alerts.buttons["Edit saved connection"]
        XCTAssertTrue(edit.waitForExistence(timeout: 5))
        XCTAssertFalse(app.alerts.buttons["Connect once"].exists)
        app.alerts.buttons["Cancel"].tap()
        XCTAssertEqual(host.value as? String, "removent://studio.local:48703")
        app.buttons["connectButton"].tap()
        XCTAssertTrue(app.alerts.buttons["Connect once"].waitForExistence(timeout: 5))
        capture("Duplicate saved connection")
        edit.tap()
        XCTAssertTrue(app.navigationBars["Edit connection"].waitForExistence(timeout: 5))
        XCTAssertEqual(name.value as? String, "Studio")
        XCTAssertEqual(host.value as? String, "studio.local")
        XCTAssertEqual(app.textFields["connectionPort"].value as? String, "48703")
        app.buttons["Cancel"].tap()
        XCTAssertEqual(saved(app).count, 1)
        XCTAssertEqual(row.identifier, id)
        XCTAssertTrue(row.label.contains("Studio"))
    }

    func testConnectOnceDoesNotReplaceSavedConnection() async throws {
        guard let (data, _) = try? await URLSession.shared.data(from: URL(string: "http://127.0.0.1:3392")!),
              let status = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              status["vnc"] is Int else { throw XCTSkip("Start the local VNC fixture") }
        let app = launch()
        let host = app.textFields["connectionHost"]
        for save in [true, false] {
            app.buttons["addConnection"].tap()
            app.buttons["VNC"].tap()
            host.tap()
            host.typeText("127.0.0.1:5901")
            if save {
                let name = app.textFields["connectionName"]
                name.tap()
                name.typeText("Studio")
                app.buttons["saveConnectionButton"].tap()
                XCTAssertTrue(saved(app).firstMatch.waitForExistence(timeout: 5))
            } else {
                app.buttons["connectButton"].tap()
            }
        }
        app.alerts.buttons["Connect once"].tap()
        XCTAssertTrue(app.staticTexts["sessionStatus"].wait(for: \.label, toEqual: "Connected", timeout: 15))
        disconnect(app)
        XCTAssertEqual(saved(app).count, 1)
        XCTAssertTrue(saved(app).firstMatch.label.contains("Studio"))
    }

    func testTemporaryConnectionFailureCanBeCorrectedWithoutSaving() async throws {
        guard let (data, _) = try? await URLSession.shared.data(from: URL(string: "http://127.0.0.1:3392")!),
              let status = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              status["vnc"] is Int else { throw XCTSkip("Start the local VNC fixture") }
        let app = launch(chinese: true)
        app.buttons["addConnection"].tap()
        app.buttons["VNC"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1")
        let port = app.textFields["connectionPort"]
        port.tap()
        port.typeText("1")
        app.buttons["dismissKeyboard"].tap()
        let remember = app.switches["saveConnection"]
        for _ in 0..<4 where !remember.isHittable { app.swipeUp() }
        remember.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(remember.value as? String, "0")
        app.buttons["connectButton"].tap()
        let edit = app.buttons["editDisconnectedConnection"]
        XCTAssertTrue(edit.waitForExistence(timeout: 10))
        edit.tap()
        XCTAssertTrue(port.waitForExistence(timeout: 5))
        XCTAssertEqual(host.value as? String, "127.0.0.1")
        XCTAssertEqual(port.value as? String, "1")
        for _ in 0..<4 where !remember.isHittable { app.swipeUp() }
        XCTAssertEqual(remember.value as? String, "0")
        capture("Correct a temporary connection")
        for _ in 0..<4 where !port.isHittable { app.swipeDown() }
        port.tap()
        port.typeText("5901")
        app.buttons["connectButton"].tap()
        XCTAssertTrue(app.staticTexts["sessionStatus"].wait(for: \.label, toEqual: "已连接", timeout: 15))
        disconnect(app)
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertEqual(saved(app).count, 0)
    }

    func testRequiredRDPUsernameGetsFocusAfterSave() {
        let app = launch()
        app.buttons["addConnection"].tap()
        app.buttons["RDP"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("work.local")
        app.buttons["saveConnectionButton"].tap()
        let issue = app.staticTexts["connectionError"]
        XCTAssertTrue(issue.waitForExistence(timeout: 5))
        let username = app.textFields["connectionUsername"]
        XCTAssertTrue(username.isHittable)
        XCTAssertLessThanOrEqual(issue.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture("Required RDP username")
        username.typeText("user")
        XCTAssertTrue(issue.waitForNonExistence(timeout: 3))
        app.buttons["saveConnectionButton"].tap()
        XCTAssertTrue(saved(app).firstMatch.waitForExistence(timeout: 5))
    }

    func testSameComputerWithDifferentRDPAccountsCanBeToldApartBeforeDeletion() throws {
        let app = launch()
        let rows = saved(app)
        for account in ["studio-editor", "studio-viewer"] {
            app.buttons["addConnection"].tap()
            app.buttons["RDP"].tap()
            let host = app.textFields["connectionHost"]
            host.tap()
            host.typeText("studio.local:3389")
            app.buttons["dismissKeyboard"].tap()
            let username = app.textFields["connectionUsername"]
            for _ in 0..<4 where !username.isHittable { app.swipeUp() }
            username.tap()
            username.typeText(account)
            app.buttons["saveConnectionButton"].tap()
            XCTAssertTrue(app.buttons["saveConnectionButton"].waitForNonExistence(timeout: 5))
            if account == "studio-editor" {
                XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 5))
                XCTAssertFalse(rows.firstMatch.label.contains(account))
            }
        }
        XCTAssertEqual(rows.count, 2)
        capture("Two accounts for the same computer")
        let editor = rows.matching(NSPredicate(format: "label CONTAINS 'studio-editor'")).firstMatch
        let viewer = rows.matching(NSPredicate(format: "label CONTAINS 'studio-viewer'")).firstMatch
        XCTAssertTrue(editor.exists && viewer.exists)
        let editorID = editor.identifier
        let actions = app.buttons["bookmarkActions-" + viewer.identifier.dropFirst("savedConnection-".count)]
        XCTAssertTrue(actions.label.contains("studio-viewer"))
        actions.tap()
        app.buttons["Delete"].tap()
        let dialog = app.alerts.firstMatch
        XCTAssertTrue(dialog.waitForExistence(timeout: 5))
        let prompt = dialog.staticTexts.allElementsBoundByIndex.map(\.label).joined()
        XCTAssertTrue(prompt.contains("studio.local:3389") && prompt.contains("studio-viewer"))
        XCTAssertFalse(prompt.contains("studio-editor"))
        capture("Confirm the selected account")
        dialog.buttons["Delete"].tap()
        XCTAssertTrue(viewer.waitForNonExistence(timeout: 5))
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows.firstMatch.identifier, editorID)
        XCTAssertFalse(rows.firstMatch.label.contains("studio-editor"))
    }

    private func fillRDPLogin(_ app: XCUIApplication) {
        app.buttons["addConnection"].tap()
        app.buttons["RDP"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("studio.local:3389")
        app.buttons["dismissKeyboard"].tap()
        let username = app.textFields["connectionUsername"]
        for _ in 0..<4 where !username.isHittable { app.swipeUp() }
        username.tap()
        username.typeText("example\n")
        app.secureTextFields["connectionPassword"].typeText("test-only")
    }

    func testCancelRDPEntryReturnsHomeWithoutOfferingToSaveTheLogin() {
        let app = launch()
        fillRDPLogin(app)
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertEqual(saved(app).count, 0)
        capture("Cancelled RDP form")
    }

    func testSwipeToCancelRDPFormDoesNotOfferToSaveTheLogin() {
        let app = launch()
        fillRDPLogin(app)
        app.buttons["dismissKeyboard"].tap()
        let bar = app.navigationBars["Add connection"]
        let handle = bar.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))
        handle.press(forDuration: 0.1, thenDragTo: handle.withOffset(CGVector(dx: 0, dy: 42)),
                     withVelocity: .slow, thenHoldForDuration: 0.4)
        XCTAssertTrue(app.buttons["saveConnectionButton"].isHittable)
        XCTAssertEqual(app.textFields["connectionUsername"].value as? String, "example")
        let password = app.secureTextFields["connectionPassword"]
        XCTAssertFalse((password.value as? String ?? "").isEmpty)
        XCTAssertNotEqual(password.value as? String, password.placeholderValue)
        handle.press(forDuration: 0.1,
                     thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.9)),
                     withVelocity: .fast, thenHoldForDuration: 0.1)
        XCTAssertTrue(app.buttons["saveConnectionButton"].waitForNonExistence(timeout: 4))
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertEqual(saved(app).count, 0)
    }

    func testTapOutsideRDPFormOnPadDoesNotOfferToSaveTheLogin() throws {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad form sheet") }
        let app = launch()
        fillRDPLogin(app)
        app.buttons["dismissKeyboard"].tap()
        let bar = app.navigationBars["Add connection"]
        XCTAssertGreaterThan(bar.frame.minY, app.frame.minY + 50)
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.07)).tap()
        XCTAssertTrue(app.buttons["saveConnectionButton"].waitForNonExistence(timeout: 4))
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertEqual(saved(app).count, 0)
    }

    func testFailedVNCConnectionCanEditTheSameComputer() {
        let app = launch(chinese: true)
        app.buttons["addConnection"].tap()
        app.buttons["VNC"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:1")
        app.buttons["connectButton"].tap()
        let edit = app.buttons["editDisconnectedConnection"]
        XCTAssertTrue(edit.waitForExistence(timeout: 12))
        capture("VNC connection refused")
        let details = app.buttons["技术详情"]
        XCTAssertTrue(details.isHittable)
        XCTAssertTrue(app.staticTexts["sessionRecoveryHint"].label.contains("VNC"))
        let diagnostic = app.staticTexts["sessionDiagnostic"]
        XCTAssertFalse(diagnostic.exists)
        details.tap()
        XCTAssertTrue(diagnostic.waitForExistence(timeout: 3))
        XCTAssertTrue(diagnostic.label.contains("VNC network"))
        capture("VNC technical details")
        edit.tap()
        XCTAssertTrue(host.waitForExistence(timeout: 5))
        XCTAssertEqual(host.value as? String, "127.0.0.1")
        let port = app.textFields["connectionPort"]
        XCTAssertEqual(port.value as? String, "1")
        port.tap()
        port.typeText("5901")
        app.buttons["saveConnectionButton"].tap()
        let row = saved(app).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertEqual(saved(app).count, 1)
        XCTAssertTrue(row.label.contains("127.0.0.1:5901"))
    }

    func testChangedDestinationExplainsWhyThePasswordCannotBeReused() {
        let app = launch()
        app.buttons["addConnection"].tap()
        app.buttons["VNC"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("studio.local:5901")
        app.buttons["dismissKeyboard"].tap()
        let password = app.secureTextFields["connectionPassword"]
        for _ in 0..<4 where !password.isHittable { app.swipeUp() }
        password.tap()
        password.typeText("test-only")
        let save = app.buttons["saveConnectionButton"]
        save.tap()
        let row = saved(app).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'bookmarkActions-'")).firstMatch.tap()
        app.buttons["Edit"].tap()
        let port = app.textFields["connectionPort"]
        port.tap()
        port.typeText("5902")
        save.tap()
        let issue = app.staticTexts["connectionError"]
        XCTAssertTrue(issue.waitForExistence(timeout: 5))
        let change = app.switches["replaceSavedPassword"]
        XCTAssertTrue(change.isHittable)
        XCTAssertLessThanOrEqual(issue.frame.maxY, app.buttons["connectButton"].frame.minY)
        XCTAssertTrue(issue.label.contains("Change saved password"))
        capture("Change of password scope")
        change.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertTrue(issue.waitForNonExistence(timeout: 3))
        XCTAssertTrue(password.waitForExistence(timeout: 3))
        let hint = app.staticTexts["passwordReplacementHint"]
        XCTAssertTrue(hint.isHittable)
        XCTAssertLessThanOrEqual(hint.frame.maxY, app.buttons["connectButton"].frame.minY)
        capture("Password replacement and removal")
        password.typeText("replacement")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertTrue(row.label.contains("studio.local:5901"))
    }

    func testChineseComputerNameFitsBesideActions() {
        let name = "工作室（主机）用于远程剪辑，书房（备用）"
        let address = "[2001:db8:1111:2222:3333:4444:5555:6666]:48702"
        for large in [false, true] {
            let app = launch(chinese: true, large: large)
            app.buttons["addConnection"].tap()
            let host = app.textFields["connectionHost"]
            host.tap()
            host.typeText(address)
            app.buttons["dismissKeyboard"].tap()
            let field = app.textFields["connectionName"]
            for _ in 0..<3 where !field.isHittable { app.swipeUp() }
            field.tap()
            field.typeText(name)
            app.buttons["saveConnectionButton"].tap()
            let row = saved(app).firstMatch
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            let menu = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'bookmarkActions-'")).firstMatch
            XCTAssertTrue(row.label.contains(name))
            XCTAssertTrue(row.label.contains(address))
            assertMinimumTouchLength(menu.frame.width)
            assertMinimumTouchLength(menu.frame.height)
            XCTAssertLessThanOrEqual(row.frame.maxX, menu.frame.minX)
            capture(large ? "Chinese computer name wrapping" : "Chinese computer name truncation")
            app.terminate()
        }
    }

    func testGestureGuideTracksTheSelectedModeBeforeConnecting() {
        let app = launch()
        app.buttons["Settings"].tap()
        // A launch-argument override would take precedence over a change made in Settings.
        let picker = app.buttons["touchModePicker"]
        if picker.value as? String != "Direct touch" {
            picker.tap()
            app.buttons["Direct touch"].tap()
        }
        let guide = app.buttons["Touch gestures"]
        guide.tap()
        XCTAssertTrue(app.staticTexts["Tap the target"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Move pointer"].exists)
        capture("Direct touch instructions")
        app.navigationBars["Touch gestures"].buttons.element(boundBy: 0).tap()
        picker.tap()
        app.buttons["Trackpad"].tap()
        XCTAssertEqual(picker.value as? String, "Trackpad")
        guide.tap()
        XCTAssertTrue(app.staticTexts["Move pointer"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Tap anywhere to click at the pointer"].exists)
        capture("Trackpad instructions")
    }

    func testPairingControlsStayVisibleWhenRotatingPhone() async throws {
        guard UIDevice.current.userInterfaceIdiom == .phone else { throw XCTSkip("Phone landscape toolbar") }
        let url = URL(string: "http://127.0.0.1:48690")!
        guard let (data, _) = try? await URLSession.shared.data(from: url),
              let fixture = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              fixture["auth_mode"] as? String == "pairing_code" else { throw XCTSkip("Start the PIN fixture") }
        let app = launch(chinese: true, large: true)
        defer { XCUIDevice.shared.orientation = .portrait }
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:48689")
        app.buttons["connectButton"].tap()
        app.alerts.buttons["信任并连接"].tap()
        let field = app.textFields["pairingPIN"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        let submit = app.buttons["pairingConnect"]
        XCTAssertLessThanOrEqual(field.frame.maxY, submit.frame.minY)
        XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY)
        capture("Portrait pairing at maximum text size")
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertGreaterThan(app.frame.width, app.frame.height)
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        capture("Landscape pairing at maximum text size")
        XCTAssertTrue(field.isHittable)
        XCTAssertGreaterThanOrEqual(field.frame.minY, app.navigationBars.firstMatch.frame.maxY)
        XCTAssertLessThanOrEqual(field.frame.maxY, keyboard.frame.minY)
        XCTAssertTrue(submit.waitForExistence(timeout: 3))
        XCTAssertLessThanOrEqual(submit.frame.maxY, field.frame.minY)
        let (response, _) = try await URLSession.shared.data(from: url)
        let status = try XCTUnwrap(JSONSerialization.jsonObject(with: response) as? [String: Any])
        field.typeText(try XCTUnwrap(status["pin"] as? String))
        XCTAssertTrue(submit.isHittable)
        submit.tap()
        XCTAssertTrue(app.staticTexts["sessionStatus"].waitForExistence(timeout: 15))
        disconnect(app)
    }

    func testChineseConnectionCodeAndSavedAddressAtLargestTextSize() throws {
        let app = launch(chinese: true, large: true)
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("123456-654321")
        XCTAssertFalse(app.buttons["saveConnectionButton"].isEnabled)
        XCTAssertFalse(app.textFields["connectionPort"].exists)
        app.buttons["dismissKeyboard"].tap()
        let remember = app.switches["saveConnection"]
        for _ in 0..<6 where !remember.isHittable { app.swipeUp() }
        XCTAssertTrue(remember.isHittable)
        capture("Remember after pairing with large Chinese text")
        app.buttons["取消"].tap()
        app.buttons["addConnection"].tap()
        let address = "[2001:db8:1111:2222:3333:4444:5555:6666]:48702"
        host.tap()
        host.typeText(address)
        app.buttons["saveConnectionButton"].tap()
        let row = saved(app).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertTrue(row.label.contains(address))
        XCTAssertEqual(row.label.components(separatedBy: "2001:db8").count, 2, "Speak an unnamed address only once")
        XCTAssertTrue(row.frame.width <= app.frame.width)
        capture("Long IPv6 with large Chinese text")
    }
}
