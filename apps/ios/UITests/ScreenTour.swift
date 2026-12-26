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

    @MainActor private func type(_ text: String, into field: XCUIElement) {
        field.tap()
        field.typeText(text)
        isTyping = true
    }

    @MainActor @discardableResult private func tap(_ label: String, line: UInt = #line) -> Bool {
        let matches = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@ AND elementType IN %@", label, [
            XCUIElement.ElementType.button.rawValue, XCUIElement.ElementType.cell.rawValue, XCUIElement.ElementType.staticText.rawValue, XCUIElement.ElementType.link.rawValue]))
        _ = matches.firstMatch.waitForExistence(timeout: 4)
        for _ in 0..<12 {
            if let found = matches.allElementsBoundByIndex.first(where: \.isHittable) { settle(found); found.tap(); return true }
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

    /// Large buttons read out their second line too.
    @MainActor private func button(_ start: String) -> XCUIElement { app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", start)).firstMatch }

    /// The button at the bottom, not a title with the same words.
    @MainActor private func press(_ label: String) {
        let found = app.buttons.matching(NSPredicate(format: "label == %@", label)).allElementsBoundByIndex.last { $0.isHittable }
        XCTAssertNotNil(found, label)
        found?.tap()
    }

    @MainActor private func back() { app.navigationBars.buttons.firstMatch.tap() }

    @MainActor func testMainScreens() {
        launch()
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 20))
        snap("01-home")
        // All four without scrolling, also with the largest text.
        for name in ["Scan a document", "Ask a question", "How do I feel?", "Add a record"] { XCTAssertTrue(button(name).isHittable, name) }
        if tap("To check") {
            snap("02-to-check")
            if tap("Condition V") { snap("03-two-versions"); back() }
        }
        tab("Records")
        snap("04-records")
        if tap("Medicines") {
            snap("05-medicines")
            if tap("Medicine A") {
                snap("06-medicine")
                if tap("The dose went down") { snap("07-change-dose"); tap("Cancel") }
            }
        }
        tab("Records")
        if tap("Allergies") { snap("08-allergies"); back() }
        if tap("Results") { snap("09-results"); back() }
        if tap("Visits and appointments") {
            snap("10-visits")
            if tap("Follow-up") { snap("11-appointment") }
        }
        tab("Records")
        if tap("Summary for a doctor") { snap("14-summary"); back() }
        app.navigationBars.buttons["Add"].firstMatch.tap()
        snap("15-add")
        if tap("More") { app.swipeUp(); snap("16-add-more") }
    }

    /// From the very first page to a saved document, in the way of the one on paper.
    @MainActor func testFirstScan() {
        launch("-signed-out", "-ask-consent")
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 20))
        snap("20-welcome-scan")
        app.swipeLeft()
        snap("21-welcome-ask")
        app.swipeLeft()
        snap("22-welcome-lock")
        tap("Create an account")
        snap("23-passkey")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["Scan your first document"].waitForExistence(timeout: 5))
        snap("24-first-scan")
        tap("Scan a document")
        snap("25-camera")
        tap("Take the picture")
        snap("26-ai-permission")
        tap("Yes, allow")
        XCTAssertTrue(app.staticTexts["This is what we read"].waitForExistence(timeout: 15))
        snap("27-found")
        tap("Save these 2")
        XCTAssertTrue(app.staticTexts["Is this right?"].waitForExistence(timeout: 5))
        snap("28-one-to-check")
        tap("Save without the dose")
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
        snap("29-saved")
        // At the largest text it is below the list.
        app.swipeUp()
        tap("Add reminders for Medicine E")
        XCTAssertTrue(app.staticTexts["Your phone will say"].waitForExistence(timeout: 5))
        snap("29a-add-reminders")
        press("Add to reminders")
        XCTAssertTrue(app.staticTexts["Your phone will say"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
        tap("Done")
        XCTAssertTrue(button("Ask a question").waitForExistence(timeout: 5))
        snap("29b-home-after")
        tab("Records")
        tap("Medicines")
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Medicine E'")).firstMatch.waitForExistence(timeout: 5))
    }

    /// Three taps for a headache that is known and for one that is not. Then the page of the symptom.
    @MainActor func testSymptoms() {
        launch()
        XCTAssertTrue(button("How do I feel?").waitForExistence(timeout: 20))
        snap("70-home")
        app.swipeUp()
        snap("71-my-health-now")
        app.swipeDown()
        button("How do I feel?").tap()
        XCTAssertTrue(app.staticTexts["Lately"].waitForExistence(timeout: 5))
        snap("72-choose-symptom")
        tap("Headache")
        snap("73-how-strong")
        tap("5 of 10")
        XCTAssertTrue(app.buttons["Undo"].waitForExistence(timeout: 5))
        snap("74-saved")
        tap("Done")
        tab("Records")
        tap("Symptoms")
        snap("75-symptoms")
        tap("Dizziness")
        snap("76-symptom")
        app.swipeUp()
        snap("77-symptom-more")
        tap("Remind me to note this")
        snap("78-remind")
        press("Add to reminders")
        XCTAssertTrue(app.buttons["Remove the reminder “How do you feel?”"].waitForExistence(timeout: 10))

        // A new account: nothing lately. Words of an emergency get the fixed sentence at once.
        launch("-signed-out")
        tap("Create an account")
        tap("Continue")
        tap("Later")
        button("How do I feel?").tap()
        snap("79-choose-first")
        // Four symptoms are more than Home shows.
        for name in ["Headache", "Cough", "Pain", "Fever"] {
            if name != "Headache" { button("How do I feel?").tap() }
            tap(name)
            tap("3 of 10")
            tap("Done")
        }
        snap("79a-home-four")
        tap("Show all")
        snap("79a-show-all")
        tab("Home")
        button("How do I feel?").tap()
        tap("Something else")
        type("Chest pain", into: app.textFields.firstMatch)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'emergency'")).firstMatch.waitForExistence(timeout: 5))
        snap("79b-emergency")
    }

    /// Three taps and the typing. The keyboard is there without a tap.
    @MainActor func testAdd() {
        launch()
        XCTAssertTrue(button("Add a record").waitForExistence(timeout: 20))
        for (kind, name) in [("Allergy", "Substance X"), ("Condition", "Condition X")] {
            tap("Add a record")
            XCTAssertTrue(app.navigationBars["What do you want to add?"].waitForExistence(timeout: 5))
            snap("80-add")
            tap(kind)
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "no tap into the field is needed")
            snap("81-add-\(kind)")
            app.typeText(name)
            snap("82-typed-\(kind)")
            app.navigationBars.buttons["Save"].firstMatch.tap()
            XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
            XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch.exists)
            XCTAssertTrue(app.buttons["Undo"].firstMatch.isHittable && app.buttons["Done"].firstMatch.isHittable)
            snap("83-saved-\(kind)")
            app.buttons["Done"].firstMatch.tap()
            XCTAssertTrue(app.buttons["Done"].firstMatch.waitForNonExistence(timeout: 5))
        }
        // Undone: back to the list, and it is nowhere.
        tap("Add a record")
        tap("Appointment")
        XCTAssertTrue(app.navigationBars.buttons["Save"].firstMatch.waitForExistence(timeout: 5))
        snap("84-add-appointment")
        app.navigationBars.buttons["Save"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
        snap("85-saved-appointment")
        app.buttons["Undo"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["What do you want to add?"].waitForExistence(timeout: 5))
        // A medicine offers its reminders.
        tap("Medicine")
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        app.typeText("Brand X")
        snap("86-add-medicine")
        app.navigationBars.buttons["Save"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
        snap("87-saved-medicine")
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Add reminders for'")).firstMatch.exists)
        app.buttons["Done"].firstMatch.tap()
        // The last line is the camera.
        XCTAssertTrue(app.buttons["Done"].firstMatch.waitForNonExistence(timeout: 5))
        tap("Add a record")
        tap("Scan a document instead")
        XCTAssertTrue(app.buttons["Take the picture"].waitForExistence(timeout: 10) || app.buttons["Yes, allow"].exists)
        launch()
        // Inside a group: straight to the form, or to a short list.
        tab("Records")
        tap("Allergies")
        app.navigationBars.buttons["Add"].firstMatch.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        app.typeText("Substance Y")
        app.navigationBars.buttons["Save"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 5))
        app.buttons["Done"].firstMatch.tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Substance Y'")).firstMatch.waitForExistence(timeout: 5))
        tab("Records")
        tap("Results")
        app.navigationBars.buttons["Add"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Blood pressure"].waitForExistence(timeout: 5))
        snap("88-add-result")
    }

    /// Adds the reminders of a medicine, stops the medicine, and sees them go.
    @MainActor func testReminders() {
        launch()
        tab("Records")
        tap("Medicines")
        tap("Medicine A")
        tap("Add to reminders")
        XCTAssertTrue(app.staticTexts["Your phone will say"].waitForExistence(timeout: 5))
        snap("60-add-reminders")
        press("Add to reminders")
        XCTAssertTrue(app.staticTexts["In your Reminders app"].waitForExistence(timeout: 5))
        snap("61-reminders-on")
        tap("Stop")
        snap("62-stop")
        tap("Save")
        XCTAssertTrue(app.alerts["Your reminders changed"].waitForExistence(timeout: 10))
        snap("63-reminders-gone")
        app.alerts.buttons.firstMatch.tap()
        XCTAssertFalse(app.staticTexts["In your Reminders app"].exists)
    }

    @MainActor func testNewAccountIsAlmostEmpty() {
        launch("-signed-out")
        tap("Create an account")
        tap("Continue")
        tap("Later")
        snap("19-empty-home")
        tab("Records")
        snap("19b-empty-records")
    }

    @MainActor func testSettings() {
        launch("-loses-records")
        tap("Settings")
        snap("30-settings")
        if tap("Reminders and calendar") { snap("30b-calendar"); back() }
        if tap("Apple Health") { snap("30f-apple-health"); back() }
        if tap("Private AI") { snap("30c-private-ai"); back() }
        if tap("App lock") { snap("30d-app-lock"); back() }
        if tap("Connected AI agents") { snap("30e-agents"); back() }
        tap("Account")
        snap("31-account")
        if tap("Add a passkey") {
            snap("32-add-passkey")
            tap("Add a passkey")
            snap("33-passkey-added")
            tap("Done")
        }
        if tap("Sign out everywhere else") {
            snap("34-sign-out-elsewhere")
            tap("Sign out everywhere else")
            snap("35-records-lost")
            tap("Go on and lose them")
            snap("36-signed-out-elsewhere")
            tap("Done")
        }
        if tap("Sign out") { snap("37-sign-out"); back() }
        if tap("Delete account") {
            snap("38-delete")
            tap("Delete account")
            XCTAssertTrue(app.buttons["Keep my account"].waitForExistence(timeout: 10))
            snap("39-deleted")
            tap("Look at my records")
            snap("40-deleted-home")
        }
    }

    /// Each of the three choices for sensitive records gives another answer.
    @MainActor func testChat() {
        func answer(_ part: String) {
            XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch.waitForExistence(timeout: 15), part)
        }
        func ask(_ text: String) {
            let field = app.descendants(matching: .any).matching(NSPredicate(format: "placeholderValue == 'Your question'")).firstMatch
            type(text, into: field)
            let send = app.buttons["Send"].firstMatch
            settle(send)
            send.tap()
        }
        launch("-ask-consent")
        tap("Ask a question")
        snap("41-chat-consent")
        tap("Yes, allow")
        snap("41b-chat-empty")
        tap("What am I taking now?")
        answer("with lunch")
        snap("42-chat-answer")
        ask("Which conditions are in my record?")
        XCTAssertTrue(app.buttons["Just this answer"].waitForExistence(timeout: 15))
        snap("43-chat-approval")
        tap("Condition Z")
        tap("Just this answer")
        answer("for this answer only")
        snap("44-chat-just-this-answer")
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Condition Z'")).firstMatch.exists)
        ask("My conditions again")
        tap("Don’t share")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'You kept some records private'")).element(boundBy: 1).waitForExistence(timeout: 15))
        snap("45-chat-not-shared")
        ask("And my conditions now?")
        tap("For this chat")
        answer("until you close this chat")
        snap("46-chat-for-this-chat")
        ask("What is my blood type?")
        answer("do not say what your blood type")
        ask("Should I stop taking Medicine A?")
        answer("I cannot advise on that")
        snap("47-chat-advice")
        ask("I have chest pain")
        answer("local emergency number")
        snap("49-chat-emergency")
        tap("More")
        tap("Your chats")
        snap("48-chats")
    }

    @MainActor private func scrollAboveKeyboard() {
        let keyboard = app.keyboards.firstMatch
        guard keyboard.exists else { return app.swipeUp(velocity: .slow) }
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let top: CGFloat = 90
        origin.withOffset(CGVector(dx: 24, dy: keyboard.frame.minY - 60)).press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: 24, dy: top + 10)))
    }

    /// The keyboard and what is above it must not hide the field in use or the button that saves.
    @MainActor private func typeEverywhere(_ name: String, save: String, inBar: Bool = true, atLeast: Int = 1, line: UInt = #line) {
        let action = inBar ? app.navigationBars.buttons[save].firstMatch : app.buttons[save].firstMatch
        XCTAssertTrue(action.waitForExistence(timeout: 8), "\(name): no \(save)", line: line)
        let kind = NSPredicate(format: "elementType IN %@", [XCUIElement.ElementType.textField.rawValue, XCUIElement.ElementType.textView.rawValue])
        // A field that was typed in has a 7. Its name and its place in the list may change while typing.
        let focused = app.descendants(matching: .any).matching(kind).matching(NSPredicate(format: "hasKeyboardFocus == YES")).firstMatch
        var done = 0, idle = 0
        while done < 6, idle < 8 {
            // A person taps only what is in view.
            let keys = app.keyboards.firstMatch
            let end = keys.exists ? keys.frame.minY - 50 : app.frame.maxY - 20
            guard let field = app.descendants(matching: .any).matching(kind).allElementsBoundByIndex.first(where: { $0.exists && $0.isHittable && $0.frame.maxY < end && $0.frame.minY > 64 && !(($0.value as? String) ?? "").contains("7") }) else {
                idle += 1
                scrollAboveKeyboard()
                continue
            }
            (done, idle) = (done + 1, 0)
            field.tap()
            let keyboard = app.keyboards.firstMatch
            guard keyboard.waitForExistence(timeout: 5), focused.waitForExistence(timeout: 5) else { XCTFail("\(name): no keyboard for field \(done)", line: line); return }
            Thread.sleep(forTimeInterval: 0.8)
            app.typeText("7")
            Thread.sleep(forTimeInterval: 0.6)
            snap("90-keyboard-\(name)-\(done)")
            // The bar of the page behind a sheet is on the screen too, so the button tells where this one ends.
            let top = inBar ? action.frame.maxY : 64
            let bottom = inBar || save == "Send" ? keyboard.frame.minY : action.frame.minY
            let seen = min(focused.frame.maxY, bottom) - max(focused.frame.minY, top)
            XCTAssertGreaterThanOrEqual(seen, min(focused.frame.height, 40), "\(name): field \(done) is hidden", line: line)
            XCTAssertTrue(action.isHittable && action.frame.maxY <= keyboard.frame.minY, "\(name): \(save) is hidden with field \(done)", line: line)
        }
        XCTAssertGreaterThanOrEqual(done, atLeast, "\(name): fields not found", line: line)
    }

    @MainActor func testKeyboard() {
        launch()
        button("How do I feel?").tap()
        tap("Something else")
        typeEverywhere("other-symptom", save: "Continue", inBar: false)
        app.buttons["Continue"].firstMatch.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        app.swipeUp(velocity: .slow)
        tap("4 of 10")
        snap("90-after-strength")
        XCTAssertTrue(app.buttons["Undo"].waitForExistence(timeout: 5))
        typeEverywhere("symptom-note", save: "Done", inBar: false)
        app.buttons["Done"].firstMatch.tap()

    }

    @MainActor func testKeyboardInForms() {
        for (kind, count) in [("Medicine", 4), ("Blood pressure", 2), ("Condition", 2), ("Test result", 3)] {
            launch()
            tab("Records")
            app.navigationBars.buttons["Add"].firstMatch.tap()
            if kind == "Blood pressure" { tap("More") }
            tap(kind)
            if kind == "Blood pressure" {
                app.textFields.firstMatch.tap()
                app.buttons["Next"].firstMatch.tap()
                Thread.sleep(forTimeInterval: 1)
                let lower = app.textFields.element(boundBy: 1)
                lower.typeText("8")
                XCTAssertLessThanOrEqual(lower.frame.maxY, app.keyboards.firstMatch.frame.minY)
                snap("90-keyboard-lower")
            }
            typeEverywhere(kind.lowercased().replacingOccurrences(of: " ", with: "-"), save: "Save", atLeast: count)
        }
    }

    @MainActor func testKeyboardInSheets() {
        launch()
        tab("Records")
        tap("Medicines")
        tap("Medicine A")
        tap("The dose went down")
        typeEverywhere("change-dose", save: "Save")
        launch()
        tab("Records")
        tap("Visits and appointments")
        tap("Follow-up")
        tap("Add the answer")
        typeEverywhere("answer", save: "Save")

        launch()
        tap("Settings")
        tap("Connected AI agents")
        tap("Add an AI agent")
        typeEverywhere("agent-code", save: "Cancel")
        launch()
        tap("Ask a question")
        typeEverywhere("chat", save: "Send", inBar: false)
    }

    /// The dose that the AI could not read is typed in.
    @MainActor func testMissingDose() {
        launch("-signed-out")
        tap("Create an account")
        tap("Continue")
        tap("Scan a document")
        tap("Take the picture")
        if app.buttons["Yes, allow"].waitForExistence(timeout: 3) { tap("Yes, allow") }
        XCTAssertTrue(app.staticTexts["This is what we read"].waitForExistence(timeout: 15))
        tap("Save these 2")
        XCTAssertTrue(app.staticTexts["Is this right?"].waitForExistence(timeout: 5))
        tap("Change it")
        if app.buttons["Instructions"].waitForExistence(timeout: 2) { app.buttons["Instructions"].tap() }
        typeEverywhere("missing-dose", save: "Done")
    }

    @MainActor func testWidgets() throws {
        guard let folder = ProcessInfo.processInfo.environment["WIDGET_PICTURES"] else { throw XCTSkip("Only for scripts/screens.sh") }
        app = XCUIApplication()
        app.launchEnvironment["WIDGET_PICTURES"] = folder
        app.launch()
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 60))
    }

    @MainActor func testPasskeyTwice() {
        launch("-signed-out", "-passkey-twice")
        tap("Create an account")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["One more time, to unlock your records"].waitForExistence(timeout: 5))
        snap("50-one-more-time")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["Scan your first document"].waitForExistence(timeout: 5))
    }

    @MainActor func testSignIn() {
        launch("-signed-out", "-other-phone")
        tap("Sign in")
        XCTAssertTrue(app.staticTexts["Add a passkey to this phone"].waitForExistence(timeout: 5))
        snap("51-offer-passkey")
        tap("Not now")
        XCTAssertTrue(button("Ask a question").waitForExistence(timeout: 5))
    }

    @MainActor func testWaysBackIn() {
        launch("-signed-out", "-others-must-sign-out")
        tap("Sign in")
        XCTAssertTrue(app.staticTexts["This phone cannot get in yet"].waitForExistence(timeout: 5))
        snap("52-others-must-sign-out")
        launch("-access-ended")
        XCTAssertTrue(app.staticTexts["Please sign in again"].waitForExistence(timeout: 20))
        snap("53-access-ended")
        tap("Sign in")
        XCTAssertTrue(button("Ask a question").waitForExistence(timeout: 5))
        launch("-log-changed")
        XCTAssertTrue(app.staticTexts["Something is wrong with your account"].waitForExistence(timeout: 20))
        snap("53a-log-changed")
        launch("-server-restored")
        tap("Sign in")
        XCTAssertTrue(app.staticTexts["Our server was restored from a backup"].waitForExistence(timeout: 10))
        snap("53c-server-restored")
        tap("Sign out everywhere else")
        XCTAssertTrue(app.staticTexts["Delete old files?"].waitForExistence(timeout: 20))
        snap("53d-old-files")
        tap("Keep them")
        XCTAssertTrue(app.staticTexts["You are signed out everywhere else"].waitForExistence(timeout: 20))
        snap("53e-something-was-added")
        tap("Look at it")
        XCTAssertTrue(app.staticTexts["Old assistant"].firstMatch.waitForExistence(timeout: 10))
        snap("53f-late-entries")
        tap("Substance Y")
        XCTAssertTrue(app.buttons["Keep"].waitForExistence(timeout: 10))
        snap("53g-late-entry")
        tap("Keep")
        XCTAssertTrue(app.buttons["Keep"].waitForNonExistence(timeout: 10))
        tap("Condition X")
        XCTAssertTrue(app.buttons["Delete"].waitForExistence(timeout: 10))
        snap("53h-late-removal")
        tap("Delete")
        XCTAssertTrue(app.staticTexts["What is in your records now stays."].waitForExistence(timeout: 10))
        app.buttons.matching(identifier: "Delete").allElementsBoundByIndex.last?.tap()
        XCTAssertTrue(app.buttons["Keep"].waitForNonExistence(timeout: 10))
        tap("Changed letter")
        XCTAssertTrue(app.buttons["Keep"].waitForExistence(timeout: 10))
        snap("53i-late-document")
        app.navigationBars.buttons.firstMatch.tap()
        app.navigationBars.buttons.firstMatch.tap()
        tap("Done")
        XCTAssertTrue(button("Ask a question").waitForExistence(timeout: 5))
        launch("-signed-out", "-passkey-unsuitable")
        tap("Create an account")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["This passkey cannot protect your records"].waitForExistence(timeout: 5))
        snap("54-passkey-unsuitable")
    }
}
