import XCTest

@MainActor
final class NativeCredentialsTests: XCTestCase {
    func testSystemAccountFocusAndCancellationAtLargeTextSize() async throws {
        guard let (data, _) = try? await URLSession.shared.data(from: URL(string: "http://127.0.0.1:48690")!),
              let fixture = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              fixture["auth_mode"] as? String == "system_account" else { throw XCTSkip("System account fixture required") }
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
                               "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        app.launch()
        app.buttons["addConnection"].tap()
        let host = app.textFields["connectionHost"]
        host.tap()
        host.typeText("127.0.0.1:48689")
        app.buttons["connectButton"].tap()
        let trust = app.buttons["Trust and connect"]
        XCTAssertTrue(trust.waitForExistence(timeout: 8))
        trust.tap()
        let username = app.textFields["authenticationUsername"]
        let password = app.secureTextFields["authenticationSystemPassword"]
        let submit = app.buttons["pairingConnect"]
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(username.waitForExistence(timeout: 10))
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertTrue(username.isHittable)
        XCTAssertLessThanOrEqual(username.frame.maxY, submit.frame.minY)
        capture(app, "System account username")
        username.typeText("example\n")
        XCTAssertTrue(password.wait(for: \.isHittable, toEqual: true, timeout: 4))
        XCTAssertLessThanOrEqual(password.frame.maxY, submit.frame.minY)
        XCTAssertLessThanOrEqual(submit.frame.maxY, keyboard.frame.minY)
        XCTAssertFalse(submit.isEnabled)
        capture(app, "System account password")
        // Only test local focus and validation. Never submit a system login.
        password.typeText("test-only")
        XCTAssertTrue(submit.isEnabled)
        XCTAssertEqual(app.switches["rememberNativeCredentials"].value as? String, "0")
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
    }

    func testRememberAutomaticallyAuthenticateEditAndRemove() async throws {
        let (data, _) = try await URLSession.shared.data(from:URL(string:"http://127.0.0.1:48690")!)
        let fixture = try JSONSerialization.jsonObject(with:data) as! [String:Any]
        guard fixture["auth_mode"] as? String == "password" else { throw XCTSkip("Password fixture required") }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--ui-testing-fresh", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch(); app.buttons["addConnection"].tap()
        app.textFields["connectionHost"].tap(); app.textFields["connectionHost"].typeText("127.0.0.1")
        let port = app.textFields["connectionPort"]
        port.tap(); port.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue, count:5) + "48689")
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        app.buttons["connectButton"].tap()
        XCTAssertTrue(app.buttons["Trust and connect"].waitForExistence(timeout:10))
        app.buttons["Trust and connect"].tap()
        let password = app.secureTextFields["authenticationPassword"]
        XCTAssertTrue(password.waitForExistence(timeout:10))
        password.tap(); password.typeText("fixture-password")
        let remember = app.switches["rememberNativeCredentials"]
        XCTAssertEqual(remember.value as? String, "0")
        remember.coordinate(withNormalizedOffset:CGVector(dx:0.9, dy:0.5)).tap()
        capture(app, "Remember native password")
        app.buttons["pairingConnect"].tap()
        try await connected(app)
        disconnect(app)
        let bookmark = app.buttons.matching(NSPredicate(format:"identifier BEGINSWITH %@", "savedConnection-")).firstMatch
        XCTAssertTrue(bookmark.waitForExistence(timeout:5)); bookmark.tap()
        try await connected(app)
        XCTAssertFalse(password.exists)
        disconnect(app)

        // Keychain edits persist independently of bookmarks. Cancelling that
        // confirmation must leave both the credential and the editor intact.
        edit(app, bookmark)
        let rememberChanges = app.switches["saveConnection"]
        for _ in 0..<5 where !rememberChanges.isHittable { app.swipeUp() }
        rememberChanges.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(rememberChanges.value as? String, "0")
        let storedToggle = app.switches["nativeRemember-password"]
        for _ in 0..<5 where !storedToggle.isHittable { app.swipeDown() }
        storedToggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(storedToggle.value as? String, "0")
        app.buttons["connectButton"].tap()
        let confirm = app.alerts.buttons["Update and connect"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        capture(app, "Separate Keychain confirmation")
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(confirm.waitForNonExistence(timeout: 4))
        XCTAssertEqual(storedToggle.value as? String, "0")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(bookmark.waitForExistence(timeout: 5))
        bookmark.tap()
        try await connected(app)
        XCTAssertFalse(password.exists)
        disconnect(app)

        edit(app, bookmark)
        let stored = app.secureTextFields["nativePassword-password"]
        for _ in 0..<5 where !stored.isHittable { app.swipeUp() }
        XCTAssertTrue(stored.waitForExistence(timeout:5)); XCTAssertTrue(stored.isHittable)
        capture(app, "Native credential editor")
        stored.tap(); stored.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue, count:32) + "wrong-password")
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        app.buttons["saveConnectionButton"].tap()
        XCTAssertTrue(bookmark.waitForExistence(timeout:5)); bookmark.tap()
        let rejected = app.staticTexts["Saved credentials were rejected. Edit the connection to update them."]
        XCTAssertTrue(rejected.waitForExistence(timeout:15)); XCTAssertFalse(password.exists)
        capture(app, "Saved authentication failure recovery")
        app.buttons["editDisconnectedConnection"].tap()
        XCTAssertTrue(app.buttons["saveConnectionButton"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.textFields["connectionHost"].value as? String, "127.0.0.1")
        let name = app.textFields["connectionName"]
        name.tap()
        name.typeText("Temporary label")
        app.buttons["dismissKeyboard"].tap()
        for _ in 0..<5 where !stored.isHittable { app.swipeUp() }
        stored.tap(); stored.typeText(String(repeating:XCUIKeyboardKey.delete.rawValue, count:32) + "fixture-password")
        if app.buttons["dismissKeyboard"].exists { app.buttons["dismissKeyboard"].tap() }
        for _ in 0..<5 where !rememberChanges.isHittable { app.swipeUp() }
        rememberChanges.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertEqual(rememberChanges.value as? String, "0")
        app.buttons["connectButton"].tap()
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        try await connected(app)
        disconnect(app)
        XCTAssertFalse(bookmark.label.contains("Temporary label"))

        edit(app, bookmark)
        let keep = app.switches["nativeRemember-password"]
        for _ in 0..<5 {
            if keep.isHittable && keep.frame.maxY < app.buttons["connectButton"].frame.minY { break }
            app.swipeUp()
        }
        keep.coordinate(withNormalizedOffset:CGVector(dx:0.9, dy:0.5)).tap()
        XCTAssertEqual(keep.value as? String, "0")
        app.buttons["saveConnectionButton"].tap()
        XCTAssertTrue(bookmark.waitForExistence(timeout:5)); bookmark.tap()
        XCTAssertTrue(password.waitForExistence(timeout:10))
        XCTAssertEqual(app.switches["rememberNativeCredentials"].value as? String, "0")
        app.buttons["disconnectButton"].tap()
    }

    private func edit(_ app: XCUIApplication, _ bookmark: XCUIElement) {
        XCTAssertTrue(bookmark.waitForExistence(timeout:5))
        bookmark.press(forDuration:1)
        app.buttons["Edit"].tap()
        XCTAssertTrue(app.buttons["saveConnectionButton"].waitForExistence(timeout:5))
    }
    private func connected(_ app: XCUIApplication) async throws {
        await fulfillment(of:[expectation(for:NSPredicate(format:"label == %@", "Connected"),
            evaluatedWith:app.staticTexts["sessionStatus"])], timeout:20)
        let canvas = app.otherElements["remoteCanvas"]
        await fulfillment(of:[expectation(for:NSPredicate { _, _ in
            (Int(canvas.value as? String ?? "0") ?? 0) > 5
        }, evaluatedWith:canvas)], timeout:15)
    }
    private func disconnect(_ app: XCUIApplication) {
        let reveal = app.buttons["showSessionControls"]
        if reveal.exists { reveal.tap() }
        app.buttons["disconnectButton"].tap()
        XCTAssertTrue(app.otherElements["remoteCanvas"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["addConnection"].wait(for: \.isHittable, toEqual: true, timeout: 5))
    }
    private func capture(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot:app.screenshot())
        attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
    }
}
