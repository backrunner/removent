import XCTest
import CloudKit
@testable import RemoventCloudSync

@MainActor
final class CloudSyncStoreTests: XCTestCase {
    private func fixture() -> [String: Any] {
        ["id": String(repeating: "a", count: 32), "payload": ["version": 1, "revision": String(repeating: "b", count: 32),
            "data": ["name": "Office", "protocol": "vnc", "host": "office.local", "port": 5900,
                     "username": "tester", "domain": "", "relay": NSNull()]], "system_fields": NSNull()]
    }
    func testEncryptedPayloadAndSystemFieldsRoundTrip() async throws {
        let store = CloudSyncStore(call: { _ in [:] }, scope: "test", isCurrent: { true })
        let record = try store.encodeRecord(fixture())
        XCTAssertNil(record["payload"])
        XCTAssertNotNil(record.encryptedValues["payload"])
        let decoded = try store.decodeRecord(record)
        let reencoded = try store.encodeRecord(decoded)
        XCTAssertEqual(reencoded.recordID, record.recordID)
        XCTAssertEqual(reencoded.encryptedValues["payload"] as? Data, record.encryptedValues["payload"] as? Data)
    }
    func testWrongZoneOrMismatchedSystemIdentityCannotBeImported() async throws {
        let store = CloudSyncStore(call: { _ in [:] }, scope: "test", isCurrent: { true })
        let wrong = CKRecord(recordType: "SavedConnection", recordID: .init(recordName: "bad", zoneID: .init(zoneName: "Other")))
        XCTAssertThrowsError(try store.decodeRecord(wrong))
        var decoded = try store.decodeRecord(store.encodeRecord(fixture()))
        decoded["id"] = String(repeating: "c", count: 32)
        XCTAssertThrowsError(try store.encodeRecord(decoded))
    }
    func testUnknownSchemaAndFieldsDoNotAdvanceStorage() async throws {
        var calls = 0
        let store = CloudSyncStore(call: { _ in calls += 1; return [:] }, scope: "test", isCurrent: { true })
        let valid = try store.encodeRecord(fixture())
        let invalid = CKRecord(recordType: "SavedConnection", recordID: .init(recordName: String(repeating: "c", count: 32), zoneID: store.zoneID))
        invalid.encryptedValues["payload"] = try JSONSerialization.data(withJSONObject: ["version": 2, "data": NSNull()]) as NSData
        do { try await store.apply([valid, invalid]); XCTFail("Future schema accepted") } catch {}
        XCTAssertEqual(calls, 0)
        var payload = fixture()["payload"] as! [String: Any]; payload["future_required_field"] = "new"
        invalid.encryptedValues["payload"] = try JSONSerialization.data(withJSONObject: payload) as NSData
        XCTAssertThrowsError(try store.decodeRecord(invalid))
    }
    func testAccountEpochRejectsLateCallbacksAndCheckpoints() async throws {
        var current = true; var calls = 0
        let store = CloudSyncStore(call: { _ in calls += 1; return [:] }, scope: "A", isCurrent: { current })
        let record = try store.encodeRecord(fixture())
        current = false
        do { try await store.apply([record]); XCTFail("Account callback accepted") } catch {}
        do { try await store.checkpoint("token"); XCTFail("Account token accepted") } catch {}
        XCTAssertEqual(calls, 0)
    }
    func testAcknowledgementRetainsTheSentBaseRevision() async throws {
        var received: [String: Any] = [:]
        let store = CloudSyncStore(call: { command in received = command; return [:] }, scope: "A", isCurrent: { true })
        let record = try store.encodeRecord(fixture())
        var value = fixture(); value["base_revision"] = "original-base"
        try await store.acknowledge([record], sent: [record.recordID.recordName: value])
        let records = try XCTUnwrap(received["records"] as? [[String: Any]])
        XCTAssertEqual(records[0]["base_revision"] as? String, "original-base")
        XCTAssertEqual(received["scope"] as? String, "A")
    }
    func testServicePausesInBackgroundAndSkipsDisabledPolling() async throws {
        var ops: [String] = []
        var enabled = false
        let service = ConnectionSyncService(pollsExternalStorage: false) { command in
            let op = command["op"] as? String ?? ""
            ops.append(op)
            if op == "enable" { enabled = command["enabled"] as? Bool ?? false }
            return ["enabled": enabled, "account_available": false, "code": enabled ? "waiting" : "off",
                    "pending": 0, "conflicts": [], "last_success": 0, "retry": 0]
        }
        defer { service.pause() }
        service.start()
        for _ in 0..<50 where ops.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(service.isRunning)
        XCTAssertEqual(ops, ["status"])
        XCTAssertFalse(service.hasActiveTimer, "Disabled iOS sync must not keep a 10s disk-polling timer")

        service.pause()
        XCTAssertFalse(service.isRunning)
        XCTAssertFalse(service.hasActiveTimer)
        let countWhilePaused = ops.count
        service.wake()
        try await Task.sleep(for: .milliseconds(30))
        XCTAssertEqual(ops.count, countWhilePaused, "Paused sync must ignore wake calls")

        service.start()
        for _ in 0..<50 where ops.count == countWhilePaused { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(service.isRunning)
        XCTAssertEqual(ops.last, "status")
    }
    func testServicePauseDoesNotReportStaleErrorsFromCancelledRefresh() async throws {
        var reportedCodes: [String] = []
        var statusEntered: CheckedContinuation<Void, Never>?
        var releaseStatus: CheckedContinuation<Void, Never>?
        let service = ConnectionSyncService(pollsExternalStorage: true) { command in
            let op = command["op"] as? String ?? ""
            if op == "report", let code = command["code"] as? String {
                reportedCodes.append(code)
            }
            if op == "status" {
                statusEntered?.resume()
                statusEntered = nil
                await withCheckedContinuation { continuation in
                    releaseStatus = continuation
                }
                throw ConnectionSyncError.storage("cancelled mid-flight")
            }
            return ["enabled": false, "account_available": false, "code": "off",
                    "pending": 0, "conflicts": [], "last_success": 0, "retry": 0]
        }
        defer { service.pause() }
        await withCheckedContinuation { entered in
            statusEntered = entered
            service.start()
        }
        XCTAssertTrue(service.hasActiveTimer, "External-storage helper keeps its polling timer while running")
        service.pause()
        XCTAssertFalse(service.hasActiveTimer)
        releaseStatus?.resume()
        releaseStatus = nil
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertTrue(reportedCodes.isEmpty, "Stale refresh error after pause must not overwrite sync status")
        XCTAssertNil(service.localError)
    }
}
