import XCTest

/// The real app and a real server on this Mac (`scripts/e2e.sh`), with a passkey made in software.
/// A record is made, sent, cleared from the phone, and opened again with nothing but the passkey.
final class ServerTest: XCTestCase {
    @MainActor private func shows(_ app: XCUIApplication, _ text: String, _ seconds: TimeInterval = 15, line: UInt = #line) {
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch.waitForExistence(timeout: seconds), "\(text) is not shown", line: line)
    }
    @MainActor private func tap(_ app: XCUIApplication, _ text: String, line: UInt = #line) {
        let match = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@", text)).firstMatch
        _ = match.waitForExistence(timeout: 10)
        for _ in 0..<8 where !match.isHittable { app.swipeUp(velocity: .slow) }
        match.tap()
    }

    @MainActor private func comesBack(kind: String) throws {
        guard let server = ProcessInfo.processInfo.environment["E2E_SERVER"] else { throw XCTSkip("Run it with scripts/e2e.sh") }
        let app = XCUIApplication()
        app.launchArguments = ["-server", server, "-debug-passkey", UUID().uuidString, "-debug-passkey-kind", kind, "-appLock", "NO"]
        app.launch()
        // An earlier test may have left its record.
        if !app.buttons["create"].waitForExistence(timeout: 10) { clear(app, leftover: true) }
        app.buttons["create"].tap()
        tap(app, "Create a passkey")
        shows(app, "Who is this record for?")
        app.buttons["add-person"].firstMatch.tap()
        app.alerts.textFields.firstMatch.typeText("Eve Example")
        app.alerts.buttons["Add"].tap()
        shows(app, "Eve Example")
        app.buttons["log"].firstMatch.tap()
        app.descendants(matching: .any)["SymptomObserved"].firstMatch.tap()
        shows(app, "For Eve Example")
        app.textViews.firstMatch.exists ? app.textViews.firstMatch.tap() : app.textFields.firstMatch.tap()
        app.typeText("Cough")
        tap(app, "Save for Eve Example")
        app.buttons["done"].firstMatch.tap()

        clear(app)
        XCTAssertTrue(app.buttons["create"].waitForExistence(timeout: 15))
        tap(app, "Sign in with a passkey")
        shows(app, "Eve Example", 30)
        app.tabBars.buttons["People"].tap()
        tap(app, "Eve Example")
        shows(app, "Cough")

        tap(app, "Sharing")
        tap(app, "Delete this record")
        app.buttons["confirm-delete"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Eve Example"].firstMatch.waitForNonExistence(timeout: 20))
        app.tabBars.buttons["Settings"].tap()
        if !app.buttons["delete-account"].exists { tap(app, "Account and server") }
        tap(app, "Delete my account")
        app.buttons["confirm-delete"].firstMatch.tap()
        XCTAssertTrue(app.buttons["create"].waitForExistence(timeout: 20))
        // The passkey opens nothing any more.
        tap(app, "Sign in with a passkey")
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 20))
        app.alerts.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["create"].exists)
    }
    /// Only after everything was sent. The server of a test that was stopped is gone, so its record never is.
    @MainActor private func clear(_ app: XCUIApplication, leftover: Bool = false) {
        app.tabBars.buttons["Settings"].tap()
        tap(app, "Account and server")
        if !leftover { shows(app, "Waiting to be sent, 0", 30) }
        tap(app, "Clear this phone")
        // The button on the page behind has the same words.
        let confirm = app.buttons["confirm-clear"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.tap()
    }

    /// Nothing below the lock can be read or pressed, not by VoiceOver either.
    @MainActor func testLockHidesThePage() throws {
        guard let server = ProcessInfo.processInfo.environment["E2E_SERVER"] else { throw XCTSkip("Run it with scripts/e2e.sh") }
        let app = XCUIApplication()
        app.launchArguments = ["-server", server, "-appLock", "YES"]
        app.launch()
        guard app.buttons["Unlock"].waitForExistence(timeout: 15) else { throw XCTSkip("This simulator has no passcode") }
        XCTAssertFalse(app.buttons["create"].exists)
        XCTAssertFalse(app.tabBars.firstMatch.exists)
    }
    /// A link from another app opens a page that asks. The script then writes and reads as that app.
    @MainActor func testAnotherAppIsConnected() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let server = environment["E2E_SERVER"], let link = environment["E2E_APP_LINK"].flatMap(URL.init(string:)) else { throw XCTSkip("Run it with scripts/e2e.sh") }
        let app = XCUIApplication()
        app.launchArguments = ["-server", server, "-debug-passkey", UUID().uuidString, "-debug-passkey-kind", "at-creation", "-appLock", "NO"]
        app.launch()
        if !app.buttons["create"].waitForExistence(timeout: 10) { clear(app, leftover: true) }
        app.buttons["create"].tap()
        tap(app, "Create a passkey")
        shows(app, "Who is this record for?")
        app.buttons["add-person"].firstMatch.tap()
        app.alerts.textFields.firstMatch.typeText("Eve Example")
        app.alerts.buttons["Add"].tap()
        shows(app, "Eve Example")

        app.open(link)
        // iOS may ask first whether this app is meant.
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Open"]
        if system.waitForExistence(timeout: 3) { system.tap() }
        shows(app, "It calls itself “Pain diary”")
        let connect = app.buttons["connect"].firstMatch
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'Eve Example'")).allElementsBoundByIndex.last?.tap()
        let writes = app.switches["It may add entries"].firstMatch
        for _ in 0..<8 where !writes.isHittable { app.swipeUp(velocity: .slow) }
        XCTAssertEqual(writes.value as? String, "0")
        writes.switches.firstMatch.exists ? writes.switches.firstMatch.tap() : writes.tap()
        XCTAssertEqual(writes.value as? String, "1")
        for _ in 0..<8 where !connect.isHittable { app.swipeUp(velocity: .slow) }
        XCTAssertEqual(connect.label, "Connect to Eve Example")
        connect.tap()
        XCTAssertTrue(connect.waitForNonExistence(timeout: 20))
        app.tabBars.buttons["People"].tap()
        tap(app, "Eve Example")
        tap(app, "Sharing")
        shows(app, "Pain diary")
        shows(app, "Reads and adds: Symptoms")
    }
    /// The file goes where the user puts it, is read back from there, and counts only then.
    @MainActor func testRecoveryFileCountsWhenItIsStored() throws {
        guard let server = ProcessInfo.processInfo.environment["E2E_SERVER"] else { throw XCTSkip("Run it with scripts/e2e.sh") }
        guard ProcessInfo.processInfo.environment["E2E_FACE"] != nil else { throw XCTSkip("Needs a simulator with a face") }
        let app = XCUIApplication()
        app.launchArguments = ["-server", server, "-appLock", "NO"]
        app.launch()
        if !app.buttons["create"].waitForExistence(timeout: 10) { clear(app, leftover: true) }
        app.buttons["create"].tap()
        app.buttons["create-local"].tap()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        app.tabBars.buttons["Settings"].tap()
        tap(app, "Backup and recovery")
        shows(app, "Not backed up")
        for saves in [false, true] {
            tap(app, "Save a recovery file")
            app.buttons["Save the recovery file"].firstMatch.tap()
            let button = app.buttons[saves ? "Save" : "Cancel"].firstMatch
            XCTAssertTrue(button.waitForExistence(timeout: 30))
            button.tap()
            if saves, app.buttons["Replace"].waitForExistence(timeout: 3) { app.buttons["Replace"].tap() }
            sleep(3)
            XCTAssertFalse(app.alerts.firstMatch.exists, app.alerts.firstMatch.debugDescription)
            app.navigationBars.buttons.firstMatch.tap()
            tap(app, "Devices")
            XCTAssertEqual(app.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] 'recovery'")).firstMatch.waitForExistence(timeout: 5), saves)
            app.navigationBars.buttons.firstMatch.tap()
            tap(app, "Backup and recovery")
        }
    }
    @MainActor func testPasskeyBringsTheRecordBack() throws { try comesBack(kind: "at-creation") }
    /// Some password managers give the key only when signing in.
    @MainActor func testPasskeyThatAnswersLater() throws { try comesBack(kind: "at-sign-in") }
}
