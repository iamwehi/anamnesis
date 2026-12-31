import XCTest

/// Walks through the Demo app the way a person would, and saves a picture of each screen.
/// `scripts/screens.sh` runs it on a phone and a tablet, in light, dark and the largest text size.
final class ScreenTour: XCTestCase {
    @MainActor private var isTyping = false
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
    /// Buttons at the bottom move up when the keyboard slides in. A tap at the old place would hit a key.
    @MainActor private func settle(_ element: XCUIElement) {
        let keyboard = app.keyboards.firstMatch
        if isTyping { _ = keyboard.waitForExistence(timeout: 3); isTyping = false }
        for _ in 0..<20 where keyboard.exists && element.exists && element.frame.maxY > keyboard.frame.minY && element.frame.minY < keyboard.frame.maxY { Thread.sleep(forTimeInterval: 0.5) }
    }

    /// With very large text the name stands above the field instead of in it.
    @MainActor private func field(_ name: String) -> XCUIElement {
        let types = [XCUIElement.ElementType.textField.rawValue, XCUIElement.ElementType.textView.rawValue]
        let match = app.descendants(matching: .any).matching(NSPredicate(format: "elementType IN %@ AND (placeholderValue == %@ OR label == %@)", types, name, name)).firstMatch
        _ = match.waitForExistence(timeout: 5)
        for _ in 0..<8 where !match.exists || !match.isHittable { app.swipeUp(velocity: .slow) }
        return match
    }
    @MainActor private func type(_ text: String, into field: XCUIElement) {
        field.tap()
        field.typeText(text)
        isTyping = true
    }

    @MainActor @discardableResult private func tap(_ label: String, line: UInt = #line) -> Bool {
        let matches = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@ AND elementType IN %@", label, [
            XCUIElement.ElementType.button.rawValue, XCUIElement.ElementType.cell.rawValue, XCUIElement.ElementType.staticText.rawValue, XCUIElement.ElementType.link.rawValue]))
        _ = matches.firstMatch.waitForExistence(timeout: 4)
        for i in 0..<30 {
            if let found = matches.allElementsBoundByIndex.first(where: \.isHittable) { settle(found); found.tap(); return true }
            if i < 12 { app.swipeUp(velocity: .slow) } else { app.swipeDown(velocity: .slow) }
        }
        XCTFail("\(label) is not on the screen", line: line)
        return false
    }

    @MainActor private func tab(_ name: String) {
        let button = app.tabBars.buttons[name].exists ? app.tabBars.buttons[name] : app.buttons[name].firstMatch
        button.tap()
    }
    /// Scrolls down if needed: with large text most of a page is below the screen.
    @MainActor private func sees(_ text: String, line: UInt = #line) {
        let match = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
        if match.waitForExistence(timeout: 5) { return }
        for _ in 0..<12 { app.swipeUp(velocity: .slow); if match.exists { return } }
        XCTFail("\(text) is not shown", line: line)
    }
    @MainActor private func press(_ identifier: String, line: UInt = #line) {
        let match = app.descendants(matching: .any).matching(identifier: identifier).firstMatch
        _ = match.waitForExistence(timeout: 4)
        for _ in 0..<20 { if match.exists, match.isHittable { settle(match); return match.tap() }; app.swipeUp(velocity: .slow) }
        XCTFail("\(identifier) is not on the screen", line: line)
    }
    @MainActor private func back() { app.navigationBars.buttons.element(boundBy: 0).tap() }
    /// No screen may say that a dose was missed.
    @MainActor private func checkWords(line: UInt = #line) {
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] 'missed'")).firstMatch.exists, line: line)
    }

    @MainActor func testDay() {
        launch()
        sees("Ann Example"); sees("Losartan"); sees("Tom Example")
        snap("today"); checkWords()
        tap("12:00"); sees("For Tom Example"); snap("dose")
        press("take")
        sees("Taken")
        tap("12:00"); sees("Logged already"); snap("dose-again"); tap("Close")
    }

    @MainActor func testQuickLogAsksForThePerson() {
        launch()
        sees("Losartan")
        press("log")
        sees("For whom?"); snap("log-person")
        tap("Tom Example"); sees("For Tom Example"); snap("log-kind")
        tap("Symptom"); sees("For Tom Example")
        type("Cough", into: app.textFields["Name"].exists ? app.textFields["Name"].firstMatch : app.textViews.firstMatch)
        snap("log-form")
        tap("Save for Tom Example"); sees("Saved"); snap("log-saved")
        press("done")
        // The next time starts with nobody chosen.
        press("log"); sees("For whom?")
    }

    @MainActor func testRecord() {
        launch()
        sees("Losartan")
        tab("People"); snap("people")
        tap("Ann Example"); sees("For Ann Example"); snap("person")
        tap("Allergies"); sees("Penicillin"); snap("allergies"); back()
        tap("Medicines"); sees("Losartan"); snap("medicines")
        tap("Losartan"); sees("Change the dose"); snap("plan"); back(); back()
        tap("Appointments"); sees("Follow-up"); snap("appointments"); back()
        tap("Timeline"); sees("Blood count"); snap("timeline")
        tap("Test result"); sees("13.9"); snap("entry"); back(); back(); back()
        tap("Tom Example"); sees("Not recorded"); tap("Allergies"); sees("does not mean that there are none"); snap("allergies-unknown")
    }

    /// The answers of the demo are written down. Only the button saves.
    @MainActor func testChat() {
        launch()
        sees("Losartan")
        tab("People"); tap("Ann Example"); press("chat")
        sees("a verified enclave run by Tinfoil"); snap("chat-consent")
        press("chat-on"); sees("local emergency number"); snap("chat-empty")
        type("She has a headache since this morning, 6 of 10", into: field("Message")); tap("Send")
        sees("Please check the card"); sees("Since this morning"); snap("chat-card")
        press("card-change"); sees("Nothing is saved yet"); snap("chat-change"); press("card-done")
        press("card-save"); sees("Saved"); snap("chat-saved")
        tap("More"); tap("Kept chats"); sees("No chats are kept"); snap("chat-history")
    }

    @MainActor func testTodayLeadsToAChatAndADocument() {
        launch()
        // First, because with large text looking for something else scrolls them away.
        press("ask"); sees("For whom?"); snap("ask-person")
        tap("Tom Example"); sees("a verified enclave run by Tinfoil"); back()
        press("scan"); sees("For whom?")
        tap("Tom Example"); sees("For Tom Example"); sees("Choose a file"); snap("document"); tap("Cancel")
        tab("Chats"); sees("Ann Example"); sees("Kept chats"); snap("chats")
        press("new-chat"); sees("a verified enclave run by Tinfoil")
    }

    @MainActor func testADocumentIsReadAndSeenBeforeItIsSent() {
        launch()
        sees("Losartan")
        tab("People"); tap("Ann Example"); tap("Timeline"); tap("Lab report.pdf"); snap("document-entry")
        press("read-document"); press("chat-on")
        sees("Only the text below is sent"); snap("document-text")
        let text = app.staticTexts["paper"]
        // The first reading on a phone prepares the recognition, which takes a while. Large text puts it below the screen.
        for _ in 0..<12 where !text.waitForExistence(timeout: 8) { app.swipeUp(velocity: .slow) }
        XCTAssertTrue(text.label.split(separator: "\n").contains { $0.contains("Potassium") && $0.contains("4.4") && $0.contains("mmol/L") }, text.label)
        // Back up, until the title no longer covers the button.
        let suggest = app.buttons["suggest"], top = app.navigationBars.firstMatch.frame.maxY
        for _ in 0..<12 where !(suggest.exists && suggest.frame.minY > top) { app.swipeDown(velocity: .slow) }
        suggest.tap(); sees("Read from “Lab report.pdf”"); snap("document-card")
        press("card-save"); sees("Saved")
    }

    @MainActor func testVisitWithTests() {
        launch()
        sees("Losartan")
        tab("People"); tap("Ann Example"); sees("For Ann Example")
        app.buttons["Add"].firstMatch.tap()
        press("VisitResultRecorded")
        sees("For Ann Example")
        type("Ear looked at", into: field("Summary"))
        tap("Save for Ann Example"); sees("What else came out of the visit?"); snap("visit-saved")
        tap("Test result"); sees("For Ann Example"); snap("test-form")
    }

    @MainActor func testNewMedicine() {
        launch()
        sees("Losartan")
        tab("People"); tap("Tom Example"); tap("Medicines")
        press("add-medicine")
        type("Paracetamol", into: field("Name"))
        tap("Save for Tom Example"); sees("When is it taken?")
        tap("Medicine plan"); sees("How often"); snap("plan-form")
    }

    @MainActor func testSettings() {
        launch()
        sees("Losartan")
        tab("Settings"); snap("settings")
        tap("Backup and recovery"); sees("Not backed up"); snap("backup"); back()
        tap("Devices"); sees("This phone"); snap("devices"); back()
        tap("Emergency card"); sees("Anyone who holds this phone"); tap("Ann Example"); sees("Penicillin"); snap("card"); back()
        tap("Reminders"); sees("Tom Example"); snap("reminders"); back()
        tap("Account and server"); sees("My account code"); snap("account"); back()
        tap("App lock"); snap("lock")
    }

    @MainActor func testWelcome() {
        launch("-empty")
        sees("Start a new record"); snap("welcome")
        press("create"); sees("nobody can reset this".capitalizedFirst); snap("welcome-create")
        press("create-local")
        sees("Who is this record for?"); snap("welcome-first-person")
        press("add-person")
        app.alerts.textFields.firstMatch.typeText("Me")
        app.alerts.buttons["Add"].tap()
        // With one person nobody is asked for.
        press("scan"); sees("For Me"); tap("Cancel")
        press("ask"); sees("a verified enclave run by Tinfoil"); back()
        sees("No doses are planned."); sees("Not backed up")
    }
}
private extension String { var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() } }
