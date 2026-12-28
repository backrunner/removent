import XCTest
@testable import RemoventMobile

@MainActor
final class ConnectionInputTests: XCTestCase {
    func testCloudStatusOnlyShowsValidLocalTimesAndUsefulActions() throws {
        var status = CloudSyncStatus()
        XCTAssertFalse(status.canRetry)
        for timestamp in [-2.0, 0, .infinity, .nan, .greatestFiniteMagnitude] {
            status.last_success = timestamp
            XCTAssertNil(status.lastSyncedTime)
        }
        let now = Date()
        status.last_success = now.timeIntervalSince1970
        let local = Calendar.current.dateComponents([.hour, .minute], from: now)
        XCTAssertEqual(status.lastSyncedTime, String(format: "%02d:%02d", try XCTUnwrap(local.hour), try XCTUnwrap(local.minute)))
        status.enabled = true
        for code in ["configuration", "upgrade_required", "conflict", "off", "syncing"] {
            status.code = code
            XCTAssertFalse(status.canRetry, code)
        }
        for code in ["waiting", "ready", "offline", "error"] {
            status.code = code
            XCTAssertTrue(status.canRetry, code)
        }
    }

    func testCloudDeletionChoosesTheReviewedSideAndRejectsAStaleChoice() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let service = try XCTUnwrap(model.cloudSync)
        let scope = "test/isolated"
        @discardableResult func sync(_ command: [String: Any]) throws -> CloudSyncStatus {
            let result = try model.call(["op": "sync", "command": command])
            return try JSONDecoder().decode(CloudSyncStatus.self, from: JSONSerialization.data(withJSONObject: result))
        }
        func apply(_ revision: String, name: String) throws -> CloudSyncStatus {
            let data: [String: Any] = ["name": name, "protocol": "vnc", "host": "studio.local", "port": 5900,
                                       "username": "", "domain": "", "relay": NSNull()]
            let record: [String: Any] = ["id": String(repeating: "a", count: 32), "system_fields": NSNull(),
                "payload": ["version": 1, "revision": String(repeating: revision, count: 32), "data": data]]
            return try sync(["op": "apply", "scope": scope, "records": [record]])
        }
        try sync(["op": "enable", "enabled": true])
        try sync(["op": "bind", "scope": scope])
        _ = try apply("b", name: "Studio")
        try model.reload()
        let bookmark = try XCTUnwrap(model.bookmarks.first)
        try model.delete(bookmark)
        let first = try XCTUnwrap(apply("c", name: "Cloud edit").conflicts.first)
        XCTAssertNil(first.local)
        XCTAssertTrue(first.removalAction.contains("iCloud"))
        XCTAssertTrue(first.removalMessage.contains("Cloud edit"))
        XCTAssertTrue(first.removalMessage.contains("studio.local:5900"))
        _ = try apply("d", name: "Newer edit")
        // Simulate a second remote edit during the deletion alert.
        await service.resolve(first, keepLocal: true)
        XCTAssertNil(service.localError)
        let latest = try XCTUnwrap(service.status.conflicts.first)
        XCTAssertEqual(latest.remote?.name, "Newer edit")
        await service.resolve(latest, keepLocal: false)
        XCTAssertTrue(service.status.conflicts.isEmpty)
        XCTAssertEqual(model.bookmarks.first?.name, "Newer edit")
        var draft = ConnectionDraft(try XCTUnwrap(model.bookmarks.first))
        draft.name = "Edited here"
        try model.save(draft)
        let deletion = try sync(["op": "removed", "scope": scope, "ids": [bookmark.id]])
        let conflict = try XCTUnwrap(deletion.conflicts.first)
        XCTAssertNil(conflict.remote)
        XCTAssertTrue(conflict.removalMessage.contains("Edited here"))
        XCTAssertFalse(conflict.removalAction.contains("iCloud"))
        await service.resolve(conflict, keepLocal: false)
        XCTAssertNil(service.localError)
        XCTAssertTrue(service.status.conflicts.isEmpty)
        XCTAssertTrue(model.bookmarks.isEmpty)
    }

    func testCopiedAddressesRoundTripThroughTheController() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        for (kind, address, host, port) in [
            (ConnectionProtocol.removent, "  mac.local:48700 ", "mac.local", 48700),
            (.removent, "removent://mac.local:48701", "mac.local", 48701),
            (.vnc, "192.0.2.5:5901", "192.0.2.5", 5901),
            (.rdp, "[2001:db8::2]:3390", "2001:db8::2", 3390),
            (.removent, "[fe80::2%en0]:65535", "fe80::2%en0", 65535)
        ] {
            var draft = ConnectionDraft()
            draft.protocol = kind
            draft.username = kind == .rdp ? "user" : ""
            draft.host = address
            draft.port = "invalid hidden port"
            XCTAssertFalse(draft.showsPort)
            try model.validate(draft)
            let id = try model.save(draft)
            let bookmark = try XCTUnwrap(model.bookmarks.first { $0.id == id })
            XCTAssertEqual(bookmark.host, host)
            XCTAssertEqual(bookmark.port, port)
            let edit = ConnectionDraft(bookmark)
            XCTAssertTrue(edit.showsPort)
            XCTAssertEqual(edit.port, String(port))
            XCTAssertEqual(edit.host, host)
        }
    }

    func testAmbiguousOrInvalidAddressesNeverFallBackToAnotherPort() throws {
        var draft = ConnectionDraft()
        draft.host = "2001:db8::4868"
        XCTAssertTrue(draft.showsPort)
        XCTAssertEqual(try draft.destination().host, draft.host)
        XCTAssertEqual(try draft.destination().port, 48688)
        for address in ["example.local:0", "[2001:db8::99]:65536"] {
            draft.host = address
            XCTAssertThrowsError(try draft.destination()) { error in
                XCTAssertEqual((error as? ConnectionIssue)?.field, .host)
            }
        }
        draft.host = "example.local"
        draft.port = "65536"
        XCTAssertThrowsError(try draft.destination()) { error in
            XCTAssertEqual((error as? ConnectionIssue)?.field, .port)
        }
        draft.host = "123456-654321"
        XCTAssertFalse(draft.showsPort)
        XCTAssertFalse(draft.title.contains("654321"))
        draft.host = "123456\u{00a0}654321"
        XCTAssertEqual(try draft.destination().host, "123456654321")
        draft.useRelay = true
        XCTAssertEqual(try draft.destination().host, "123456654321")
        XCTAssertEqual(try draft.destination().port, 0)
        draft.host = "office:1234"
        XCTAssertEqual(try draft.destination().host, "office:1234")
        XCTAssertEqual(try draft.destination().port, 0)
    }

    func testFormErrorsUseTheActualControllerResponseAndCorrectField() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft()
        func check(_ field: ConnectionField) {
            XCTAssertThrowsError(try model.validate(draft)) { error in
                let issue = ConnectionIssue.from(error, draft: draft)
                XCTAssertEqual(issue.field, field)
                XCTAssertFalse(issue.message.hasPrefix("connection."))
            }
        }
        draft.host = "https://invalid"
        check(.host)
        draft.host = "office"
        draft.useRelay = true
        check(.relayEndpoint)
        draft.relayEndpoint = "removent://relay.example:443"
        draft.relayServerName = "relay.example:443"
        check(.relayServerName)
        draft.relayServerName = "relay.example"
        try model.validate(draft)
        draft.host = "invalid room"
        check(.host)
        draft.useRelay = false
        draft.protocol = .rdp
        draft.host = "pc.local"
        check(.username)
    }

    func testReturnKeySkipsHiddenFields() {
        var draft = ConnectionDraft()
        XCTAssertEqual(draft.nextField(after: .host), .port)
        XCTAssertEqual(draft.nextField(after: .port), .name)
        XCTAssertNil(draft.nextField(after: .name))
        draft.host = "123456-654321"
        XCTAssertEqual(draft.nextField(after: .host), .name)
        draft.useRelay = true
        XCTAssertEqual(draft.nextField(after: .name), .relayEndpoint)
        XCTAssertEqual(draft.nextField(after: .relayServerName), .password)
        XCTAssertNil(draft.nextField(after: .password))
        draft.useRelay = false
        draft.protocol = .rdp
        XCTAssertEqual(draft.nextField(after: .name), .username)
        XCTAssertEqual(draft.nextField(after: .username), .password)
        XCTAssertEqual(draft.nextField(after: .password), .domain)
        XCTAssertNil(draft.nextField(after: .domain))
    }

    func testSessionAdviceRequiresAnExplicitReasonAndKeepsTheDiagnostic() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        let diagnostic = "VNC network: Connection refused"
        for failure in [SessionFailure.network, .vncAuthentication, .vncNetwork, .inputTimeout] {
            model.accept(["type": "closed", "generation": model.generation, "error": diagnostic,
                          "reason": failure.rawValue])
            XCTAssertEqual(model.sessionFailure, failure)
            XCTAssertFalse(failure.advice.isEmpty)
            XCTAssertEqual(model.error, diagnostic)
        }
        model.accept(["type": "closed", "generation": model.generation, "error": diagnostic, "reason": "unknown"])
        XCTAssertNil(model.sessionFailure)
        XCTAssertEqual(model.error, diagnostic)
        let certificate = "Certificate changed for saved_native_credentials_failed"
        model.accept(["type": "closed", "generation": model.generation, "error": certificate])
        XCTAssertNil(model.sessionFailure)
        XCTAssertEqual(model.error, certificate)
    }

    func testDuplicateAndRemovedBookmarksProduceActionableErrors() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft()
        draft.host = "one.local"
        try model.save(draft)
        draft.host = "two.local"
        let id = try model.save(draft)
        let saved = try XCTUnwrap(model.bookmarks.first { $0.id == id })
        var edit = ConnectionDraft(saved)
        edit.host = "one.local"
        XCTAssertThrowsError(try model.save(edit)) { error in
            XCTAssertEqual(ConnectionIssue.from(error, draft: edit).field, .host)
        }
        XCTAssertEqual(model.bookmarks.count, 2)
        try model.delete(saved)
        edit.host = "two.local"
        XCTAssertThrowsError(try model.save(edit)) { error in
            let issue = ConnectionIssue.from(error, draft: edit)
            XCTAssertFalse(issue.message.contains("serialization:"))
            XCTAssertNil(issue.field)
        }
    }

    func testNewFormCannotClearAnExistingNameQualityOrKeychainPassword() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer {
            for bookmark in model.bookmarks { XCTAssertNoThrow(try model.delete(bookmark)) }
            try? FileManager.default.removeItem(at: directory)
        }
        var original = ConnectionDraft()
        original.protocol = .vnc
        original.host = "studio.local:5901"
        original.name = "Studio"
        original.videoQuality = .high
        original.password = "synthetic-password"
        let id = try model.save(original)
        var duplicate = ConnectionDraft()
        duplicate.protocol = .vnc
        duplicate.host = "studio.local"
        duplicate.port = "5901"
        for password in ["", "replacement"] {
            duplicate.password = password
            XCTAssertThrowsError(try model.save(duplicate)) { error in
                XCTAssertEqual((error as? ExistingConnection)?.bookmark.id, id)
            }
        }
        XCTAssertEqual(model.bookmarks.count, 1)
        let saved = try XCTUnwrap(model.bookmarks.first)
        XCTAssertEqual(saved.name, "Studio")
        XCTAssertEqual(saved.video_quality, .high)
        XCTAssertTrue(saved.password_hint)
        try model.validate(ConnectionDraft(saved))
    }

    func testDeletionRequiresTheSameDestinationAndAccountTheUserConfirmed() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft()
        draft.host = "studio.local:3389"
        draft.protocol = .rdp
        draft.username = "editor"
        try model.save(draft)
        let confirmation = try XCTUnwrap(model.bookmarks.first)
        // Another writer can change the record without updating an open alert.
        let writer = ControllerModel(storageDirectory: directory, startServices: false)
        var edit = ConnectionDraft(confirmation)
        edit.username = "viewer"
        try writer.save(edit)
        XCTAssertThrowsError(try model.delete(confirmation))
        let refreshed = try XCTUnwrap(model.bookmarks.first)
        XCTAssertEqual(refreshed.id, confirmation.id)
        XCTAssertEqual(refreshed.username, "viewer")
        try model.delete(refreshed)
        XCTAssertTrue(model.bookmarks.isEmpty)
    }

    func testOnlyIndistinguishableRowsShowTheAccountAndSyncImpact() {
        let original = Bookmark(id: "a", name: "Studio", protocol: .rdp, host: "studio.local", port: 3389,
                                username: "editor", domain: "WORK", accept_invalid_certificate: false,
                                credentials_review_required: false, password_hint: true)
        var other = original
        other.id = "b"
        other.domain = "HOME"
        var named = other
        named.id = "c"
        named.name = "Different"
        let rows = ComputerList(bookmarks: [original, other, named], devices: [], search: "studio")
        XCTAssertEqual(rows.account(for: original), "WORK\\editor")
        XCTAssertEqual(rows.account(for: other), "HOME\\editor")
        XCTAssertNil(rows.account(for: named))
        XCTAssertTrue(ComputerList(bookmarks: [original, other], devices: [], search: "editor").saved.isEmpty)
        var sync = CloudSyncStatus()
        XCTAssertFalse(original.deletionMessage(account: nil, sync: sync).contains("iCloud"))
        sync.account_available = true
        let confirmation = original.deletionMessage(account: rows.account(for: original), sync: sync)
        XCTAssertTrue(confirmation.contains("iCloud"))
        XCTAssertTrue(confirmation.contains("WORK\\editor"))
        XCTAssertFalse(confirmation.contains("HOME"))
        sync.enabled = true
        let synced = original.deletionMessage(account: rows.account(for: original), sync: sync)
        XCTAssertNotEqual(confirmation, synced)
        XCTAssertTrue(synced.contains("iCloud"))
    }

    func testLocalSearchRunsAfterDeduplicationAndIgnoresPrivateData() {
        let saved = Bookmark(id: "test", name: "工作室", protocol: .removent, host: "studio.local", port: 48688,
                             username: "private", domain: "", accept_invalid_certificate: false,
                             credentials_review_required: false, password_hint: false)
        let devices = [
            NearbyDevice(id: "same", name: "Other name", host: "192.0.2.2", port: 48688, protocol: .removent,
                         advertisedHosts: ["STUDIO.local."]),
            NearbyDevice(id: "different", name: "Office", host: "2001:db8::5", port: 5900, protocol: .vnc)
        ]
        func results(_ search: String) -> ComputerList {
            ComputerList(bookmarks: [saved], devices: devices, search: search)
        }
        XCTAssertEqual(results("  ").nearby.map(\.id), ["different"])
        XCTAssertEqual(results(" 工作 ").saved.map(\.id), ["test"])
        XCTAssertEqual(results("STUDIO.local:48").saved.map(\.id), ["test"])
        XCTAssertTrue(results("private").saved.isEmpty)
        XCTAssertTrue(results("Other name").nearby.isEmpty)
        XCTAssertEqual(results("vnc").nearby.map(\.id), ["different"])
        XCTAssertEqual(results("[2001:db8::5]:5900").nearby.map(\.id), ["different"])
    }

    func testRetryAndEditTrackBookmarkIdentityAcrossListChanges() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft()
        draft.name = "Same name"
        draft.host = "127.0.0.1"
        draft.port = "5998"
        try model.save(draft)
        draft.port = "5999"
        draft.bookmarkID = try model.save(draft)
        draft.rememberOnConnect = true
        try model.connect(draft)
        model.accept(["generation": model.generation, "type": "closed",
                      "reason": "saved_native_credentials_failed", "error": "Authentication failed"])
        XCTAssertEqual(model.sessionBookmark?.id, draft.bookmarkID)
        XCTAssertEqual(model.sessionBookmark?.port, 5999)
        XCTAssertTrue(model.savedCredentialsRejected)
        model.retry()
        XCTAssertFalse(model.savedCredentialsRejected)
        let bookmark = try XCTUnwrap(model.sessionBookmark)
        var edit = ConnectionDraft(bookmark)
        XCTAssertTrue(edit.canEditNativeCredentials)
        edit.rememberOnConnect = false
        edit.port = "5998"
        XCTAssertFalse(edit.canEditNativeCredentials)
        try model.connect(edit)
        XCTAssertNil(model.sessionBookmarkID, "An unsaved change of destination must not edit a different computer")
        guard case .temporary(let corrected) = model.sessionEditor else { return XCTFail("Missing temporary draft") }
        XCTAssertEqual(corrected.port, "5998")
        XCTAssertNil(corrected.bookmarkID)
        XCTAssertFalse(corrected.rememberOnConnect)
        XCTAssertFalse(corrected.canEditNativeCredentials)
        try model.connect(bookmark)
        XCTAssertEqual(model.sessionBookmark?.id, bookmark.id)
        try model.delete(bookmark)
        XCTAssertNil(model.sessionBookmark)
        XCTAssertNil(model.sessionEditor)
        model.disconnect()
        XCTAssertNil(model.sessionBookmarkID)
    }

    func testCorrectionDoesNotRetainPasswordsOrExposeAnExpiredInvitation() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var draft = ConnectionDraft()
        draft.host = "127.0.0.1:5999"
        draft.protocol = .vnc
        draft.name = "Screen"
        draft.username = "example"
        draft.password = "test-only"
        draft.rememberOnConnect = false
        draft.nativeCredentials = [NativeCredential(host: [], mode: "password", value: "test-only", remember: true)]
        draft.nativeCredentialRequest = ["password": "test-only"]
        try model.connect(draft)
        guard case .temporary(let edit) = model.sessionEditor else { return XCTFail("Missing temporary draft") }
        XCTAssertEqual(edit.name, "Screen")
        XCTAssertEqual(edit.username, "example")
        XCTAssertEqual(edit.host, draft.host)
        XCTAssertFalse(edit.rememberOnConnect)
        XCTAssertTrue(edit.password.isEmpty)
        XCTAssertTrue(edit.nativeCredentials.isEmpty)
        XCTAssertNil(edit.nativeCredentialRequest)
        model.disconnect()
        XCTAssertNil(model.sessionEditor)

        var invitation = ConnectionDraft()
        invitation.host = "123456-654321"
        invitation.rememberOnConnect = false
        try model.connect(invitation)
        guard case .temporary(let retry) = model.sessionEditor else { return XCTFail("Missing invitation correction") }
        XCTAssertTrue(retry.host.isEmpty)
        model.accept(["type": "ready", "generation": model.generation,
                      "resolved": ["host": "studio.local", "port": 48777]])
        guard case .temporary(let resolved) = model.sessionEditor else { return XCTFail("Missing resolved computer") }
        XCTAssertEqual(resolved.host, "studio.local")
        XCTAssertEqual(resolved.port, "48777")
        XCTAssertTrue(model.bookmarks.isEmpty)
        XCTAssertFalse(resolved.canEditNativeCredentials)
        model.accept(["type": "closed", "generation": model.generation,
                      "reason": "saved_native_credentials_failed", "error": "Rejected"])
        guard case .temporary(var failed) = model.sessionEditor else { return XCTFail("No credential correction") }
        XCTAssertTrue(failed.canEditNativeCredentials)
        failed.host = "other.local"
        XCTAssertFalse(failed.canEditNativeCredentials)
    }

    func testDirectConnectionCannotCarryARelayPasswordOrPortZero() throws {
        let relay = RelayRoute(endpoint: "removent://relay.example:443", transport: "websocket",
                               server_fingerprint: "", host_fingerprint: "")
        let saved = Bookmark(id: "relay", name: "", protocol: .removent, host: "studio", port: 0, username: "",
                             domain: "", accept_invalid_certificate: false, relay: relay,
                             credentials_review_required: false, password_hint: true)
        var edit = ConnectionDraft(saved)
        XCTAssertEqual(ComputerList(bookmarks: [saved], devices: [], search: "relay.example").saved.count, 1)
        XCTAssertTrue(edit.canEditNativeCredentials)
        XCTAssertEqual(edit.credentialID, saved.id)
        XCTAssertEqual(try edit.destination().port, 0)
        edit.useRelay = false
        XCTAssertTrue(edit.showsPort)
        XCTAssertNil(edit.credentialID)
        XCTAssertFalse(edit.canEditNativeCredentials)
        edit.password = "relay-only"
        let request = try edit.request(audio: false, clipboard: false)
        XCTAssertEqual(request["port"] as? Int, 48688)
        XCTAssertEqual(request["password"] as? String, "")
        XCTAssertNil(request["relay"])
    }

    func testPairingAnAlreadySavedComputerPreservesItsNameAndQuality() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var saved = ConnectionDraft()
        saved.host = "studio.local"
        saved.name = "Studio"
        saved.videoQuality = .ultra
        let id = try model.save(saved)
        var invitation = ConnectionDraft()
        invitation.host = "123456-654321"
        invitation.rememberOnConnect = true
        try model.connect(invitation)
        XCTAssertNil(model.sessionBookmarkID)
        model.accept(["type": "ready", "generation": model.generation,
                      "resolved": ["host": "studio.local", "port": 48688]])
        XCTAssertEqual(model.sessionBookmarkID, id)
        XCTAssertEqual(model.sessionTitle, "Studio")
        XCTAssertEqual(model.sessionBookmark?.video_quality, .ultra)
        XCTAssertEqual(model.bookmarks.count, 1)
        let retry = try XCTUnwrap(model.retryCommand?["request"] as? [String: Any])
        XCTAssertEqual(retry["host"] as? String, "studio.local")
        XCTAssertNil(model.error)
    }

    func testInvitationInEditorCannotReplaceTheOriginalComputer() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let model = ControllerModel(storageDirectory: directory, startServices: false)
        defer { model.disconnect(); try? FileManager.default.removeItem(at: directory) }
        var saved = ConnectionDraft()
        saved.host = "original.local"
        let original = try model.save(saved)
        var invitation = ConnectionDraft(try XCTUnwrap(model.bookmarks.first))
        invitation.host = "123456-654321"
        invitation.rememberOnConnect = true
        try model.connect(invitation)
        model.accept(["type": "ready", "generation": model.generation,
                      "resolved": ["host": "new.local", "port": 48700]])
        XCTAssertEqual(model.bookmarks.count, 2)
        XCTAssertEqual(model.bookmarks.first { $0.id == original }?.host, "original.local")
        XCTAssertEqual(model.sessionBookmark?.host, "new.local")
        XCTAssertNotEqual(model.sessionBookmarkID, original)
        XCTAssertFalse(model.bookmarks.contains { $0.host.contains("123456") })
    }
}
