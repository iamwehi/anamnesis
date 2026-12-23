import XCTest

/// Walks through the Demo app the way a person would, and saves a picture of each screen.
/// `scripts/screens.sh` runs it on a phone and a tablet, in light, dark and the largest text size.
final class ScreenTour: XCTestCase {
    private var app: XCUIApplication!
    private var count = 0

    override func setUp() {
        continueAfterFailure = true
    }

    @MainActor private func launch(_ arguments: String...) {
        app = XCUIApplication()
        app.launchArguments = arguments
        app.launch()
    }

    @MainActor private func snap(_ name: String) {
        // Lets the push or sheet animation end.
        Thread.sleep(forTimeInterval: 0.8)
        count += 1
        let png = XCUIScreen.main.screenshot().pngRepresentation
        guard let folder = ProcessInfo.processInfo.environment["SCREENS"] else {
            let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
            attachment.name = name
            attachment.lifetime = .keepAlways
            return add(attachment)
        }
        XCTAssertNoThrow(try png.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name + ".png")))
    }

    /// Finds it by the start of its label and scrolls down to it if needed.
    @MainActor @discardableResult private func tap(_ label: String, line: UInt = #line) -> Bool {
        let matches = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@ AND elementType IN %@", label, [
            XCUIElement.ElementType.button.rawValue, XCUIElement.ElementType.cell.rawValue, XCUIElement.ElementType.staticText.rawValue, XCUIElement.ElementType.link.rawValue]))
        _ = matches.firstMatch.waitForExistence(timeout: 4)
        for _ in 0..<12 {
            if let found = matches.allElementsBoundByIndex.first(where: \.isHittable) { found.tap(); return true }
            app.swipeUp(velocity: .slow)
        }
        XCTFail("\(label) is not on the screen", line: line)
        return false
    }

    @MainActor private func tab(_ name: String) {
        let bar = app.tabBars.buttons[name]
        // On a narrow iPad the last tab is outside the bar until it is scrolled.
        if bar.waitForExistence(timeout: 3), !bar.isHittable { app.tabBars.firstMatch.swipeLeft() }
        if bar.exists, bar.isHittable { bar.tap() } else { tap(name) }
        // A second tap goes back to the first screen of the tab.
        if bar.exists, bar.isHittable { bar.tap() }
    }

    @MainActor private func back() { app.navigationBars.buttons.firstMatch.tap() }

    @MainActor func testMainScreens() {
        launch()
        XCTAssertTrue(app.staticTexts["Medicine A"].firstMatch.waitForExistence(timeout: 20))
        snap("01-today")
        if tap("Settings") {
            snap("02-settings")
            if tap("Devices and agents") { snap("03-devices"); back() }
            tap("Done")
        }

        tab("Medicines")
        snap("04-medicines")
        if tap("Medicine A") {
            snap("05-course")
            if tap("The dose went down") { snap("06-change-dose"); tap("Cancel") }
        }

        tab("Symptoms")
        snap("07-symptoms")
        if tap("Dizziness") {
            snap("08-symptom")
            if tap("Log an entry") { snap("09-symptom-entry"); tap("Cancel") }
        }

        tab("Care")
        snap("10-care")
        if tap("Follow-up") { snap("11-appointment") }

        tab("Records")
        snap("12-records")
        if tap("Suggestions to check") { snap("13-suggestions"); back() }
        if tap("Allergies") { snap("14-allergies"); back() }
        if tap("Summary for a doctor") { snap("15-summary"); back() }
        if tap("Ask about your record") {
            let field = app.descendants(matching: .any).matching(NSPredicate(format: "placeholderValue BEGINSWITH 'For example'")).firstMatch
            field.tap()
            field.typeText("Why was my dose lowered?")
            app.buttons.matching(NSPredicate(format: "label == 'Ask'")).allElementsBoundByIndex.last?.tap()
            XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Your dose of'")).firstMatch.waitForExistence(timeout: 8))
            snap("16-answer")
        }
    }

    @MainActor func testScanAndAccept() {
        launch()
        tab("Records")
        tap("Suggestions to check")
        // The three belong together. Each needs its own tick.
        for _ in 0..<3 {
            let open = app.switches.matching(NSPredicate(format: "value == '0'"))
            for _ in 0..<12 where !(open.allElementsBoundByIndex.contains { $0.isHittable }) { app.swipeUp(velocity: .slow) }
            guard let next = open.allElementsBoundByIndex.first(where: \.isHittable) else { return XCTFail("no tick to set") }
            next.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.5)).tap()
        }
        tap("Add the checked ones")
        XCTAssertTrue(app.staticTexts["Nothing to check"].waitForExistence(timeout: 5))
        tab("Medicines")
        XCTAssertTrue(app.staticTexts["Medicine E"].firstMatch.waitForExistence(timeout: 5))
    }

    /// The sheet and the notices of the last round: safety, calendar, passkeys.
    @MainActor func testSettings() {
        launch()
        tap("Settings")
        if tap("Calendar and reminders") { snap("30-calendar"); back() }
        if tap("Passkeys") { snap("31-passkeys"); back() }
        if tap("Check my recovery words") { snap("32-check-words"); tap("Cancel") }
        if tap("I lost my recovery words") { snap("33-move"); tap("Cancel") }
        if tap("A device was lost or stolen") { snap("34-stolen"); tap("Cancel") }
        if tap("Delete my account") { snap("35-delete") }
    }

    @MainActor func testWidgets() throws {
        guard let folder = ProcessInfo.processInfo.environment["WIDGET_PICTURES"] else { throw XCTSkip("Only for scripts/screens.sh") }
        app = XCUIApplication()
        app.launchEnvironment["WIDGET_PICTURES"] = folder
        app.launch()
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 60))
    }

    @MainActor func testSignUp() {
        launch("-signed-out")
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 20))
        snap("20-welcome")
        tap("Create an account")
        snap("21-before-you-start")
        tap("Create a passkey")
        XCTAssertTrue(app.buttons["I wrote them down"].waitForExistence(timeout: 5))
        snap("22-recovery-words")
        tap("I wrote them down")
        snap("23-check-words")
    }

    @MainActor func testJoin() {
        launch("-signed-out")
        tap("Add this device with another one")
        snap("24-join")
        XCTAssertTrue(app.buttons["They match"].waitForExistence(timeout: 10))
        snap("25-compare-words")
        tap("They match")
        XCTAssertTrue(app.staticTexts["Today"].firstMatch.waitForExistence(timeout: 5))
    }
}
