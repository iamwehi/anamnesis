import XCTest

/// The real app with a real server on this Mac: signs in as a second phone, syncs both ways, puts a medicine into the real
/// Reminders app, signs everyone else out and is signed out by the other phone, closes and keeps the account, and signs up. `scripts/e2e.sh` starts the server (e2e/) and runs this.
/// The passkey is the software one of Debug builds: system passkeys need a public domain.
final class RealTour: XCTestCase {
    private var app: XCUIApplication!
    private var host = ""

    @MainActor func testSecondPhone() async throws {
        continueAfterFailure = false
        guard let host = ProcessInfo.processInfo.environment["E2E_HOST"] else { throw XCTSkip("Only for scripts/e2e.sh") }
        self.host = host
        app = XCUIApplication()
        let server = try await ask("server"), user = try await ask("user")
        app.launchArguments = ["-server", server, "-debug-passkey", "first", "-debug-passkey-user", user]
        app.launch()

        // The real core opened its database and the Keychain, or this screen would not come.
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 40))
        snap("1-welcome")
        tap("Sign in")
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 60), app.debugDescription)
        snap("2-home")

        // The records of the first phone are here.
        tab("Records")
        tap("Medicines")
        tap("Testafen")
        XCTAssertTrue(text("200\u{a0}mg").waitForExistence(timeout: 10) || text("200 mg").exists, app.debugDescription)

        // The real Reminders app.
        tap("Add to reminders")
        XCTAssertTrue(app.staticTexts["Your phone will say"].waitForExistence(timeout: 10))
        snap("3-reminder-text")
        // The last one: the page behind has a button with the same words.
        try XCTUnwrap(app.buttons.matching(NSPredicate(format: "label == 'Add to reminders'")).allElementsBoundByIndex.last { $0.isHittable }).tap()
        allow()
        XCTAssertTrue(app.staticTexts["In your Reminders app"].waitForExistence(timeout: 20), app.debugDescription)
        snap("4-reminder-on")

        // The dose goes down on the other phone. Here the reminder follows, and the user is told.
        _ = try await ask("lower")
        comeBack()
        let told = app.alerts["Your reminders changed"]
        XCTAssertTrue(told.waitForExistence(timeout: 40), app.debugDescription)
        XCTAssertTrue(told.staticTexts.matching(NSPredicate(format: "label CONTAINS '100\u{a0}mg' OR label CONTAINS '100 mg'")).firstMatch.exists)
        snap("5-reminder-changed")
        told.buttons.firstMatch.tap()
        let reminders = XCUIApplication(bundleIdentifier: "com.apple.reminders")
        reminders.launch()
        try await Task.sleep(nanoseconds: 4_000_000_000)
        snap("6-reminders-app")
        app.activate()

        // A change made here arrives there.
        tap("Pause")
        tap("Save")
        XCTAssertTrue(told.waitForExistence(timeout: 20))
        told.buttons.firstMatch.tap()
        try await until("the pause arrives at the first phone") { try await self.ask("show").contains("\"pause\"") }

        // Symptoms go both ways. Three taps, and it is saved.
        tab("Home")
        button("How do I feel?").tap()
        tap("Test headache")
        tap("6 of 10")
        XCTAssertTrue(app.buttons["Undo"].waitForExistence(timeout: 10))
        snap("6b-noted")
        tap("Done")
        try await until("the headache arrives at the first phone") { try await self.ask("show").contains("\"severity\":6") }
        _ = try await ask("feel/9")
        comeBack()
        tab("Records")
        tap("Symptoms")
        tap("Test headache")
        tap("Year")
        find(text("6 · Moderate"))
        find(text("9 · Severe"))
        snap("6c-both-notes")

        // A medicine typed in here.
        tab("Records")
        app.navigationBars.buttons["Add"].firstMatch.tap()
        tap("Medicine")
        let name = app.textFields.firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 10))
        name.tap()
        name.typeText("Typedafen")
        snap("6d-typed-medicine")
        tap("Save")
        XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 20))
        app.buttons["Done"].firstMatch.tap()
        try await until("the typed medicine arrives at the first phone") { try await self.ask("show").contains("Typedafen") }

        // An allergy and a condition, from Home.
        tab("Home")
        for (kind, name) in [("Allergy or bad reaction", "Typed allergy"), ("Condition", "Typed condition")] {
            tap("Add a record")
            tap(kind)
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10))
            app.typeText(name)
            snap("6e-typed-\(kind)")
            tap("Save")
            XCTAssertTrue(app.staticTexts["Saved"].waitForExistence(timeout: 20))
            app.buttons["Done"].firstMatch.tap()
            try await until("\(name) arrives at the first phone") { try await self.ask("show").contains(name) }
        }

        // A suggestion of the agent and a record of the other phone arrive after coming back.
        _ = try await ask("propose/Suggested")
        _ = try await ask("write/Stranger")
        comeBack()
        tab("Home")
        XCTAssertTrue(text("To check: 1").waitForExistence(timeout: 30))
        snap("7-to-check")
        tab("Records")
        tap("Conditions")
        XCTAssertTrue(text("Stranger").waitForExistence(timeout: 10))

        // The test server has no AI service: the question is kept, the message is clear, and it can be tried again.
        tab("Home")
        button("Ask a question").tap()
        tap("Yes, allow")
        tap("What am I taking now?")
        let again = app.buttons["Try again"]
        XCTAssertTrue(again.waitForExistence(timeout: 60))
        snap("8-chat-no-service")
        again.tap()
        XCTAssertTrue(again.waitForExistence(timeout: 60))
        tap("Close")

        // The scan says the same, and the picture can be kept.
        button("Scan a document").tap()
        // iOS asks for the camera first. Then it says that the simulator has none.
        let camera = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"].firstMatch
        for _ in 0..<5 where camera.waitForExistence(timeout: 10) {
            camera.tap()
            if camera.waitForNonExistence(timeout: 5) { break }
        }
        let noCamera = app.buttons["OK"].firstMatch
        for _ in 0..<5 where noCamera.waitForExistence(timeout: 15) {
            noCamera.tap()
            if noCamera.waitForNonExistence(timeout: 5) { break }
        }
        tap("Choose a photo or file")
        tap("Photo")
        let photo = app.scrollViews.images.matching(NSPredicate(format: "label BEGINSWITH 'Photo'")).firstMatch
        XCTAssertTrue(photo.waitForExistence(timeout: 30), app.debugDescription)
        photo.tap()
        app.buttons["Add"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Only keep the picture"].waitForExistence(timeout: 90), app.debugDescription)
        snap("8b-scan-no-service")
        tap("Only keep the picture")
        XCTAssertTrue(app.staticTexts["The picture is saved"].waitForExistence(timeout: 60))
        tap("Done")

        // A picture that this phone cannot open. The user sees that first and goes back, so the other phone can go on.
        _ = try await ask("lose")
        comeBack()
        tab("Records")
        tap("Documents")
        XCTAssertTrue(text("Test letter").waitForExistence(timeout: 30))
        tab("Home")
        tap("Settings")
        tap("Account")
        tap("Sign out everywhere else")
        tap("Sign out everywhere else")
        XCTAssertTrue(app.staticTexts["Some files will be lost"].waitForExistence(timeout: 60), app.debugDescription)
        snap("9a-files-lost")
        _ = try await ask("unsent/Held")
        let held = try await ask("show")
        XCTAssertTrue(held.contains("waiting 1"), held)
        tap("Go back")
        try await until("the other phone goes on") { try await self.ask("show").contains("waiting 0") }
        _ = try await ask("found")
        close()

        // The other phone was lost. It has a change that it did not send.
        _ = try await ask("save")
        _ = try await ask("unsent/Forgotten")
        tap("Settings")
        tap("Account")
        tap("Sign out everywhere else")
        snap("9-sign-out-elsewhere")
        tap("Sign out everywhere else")
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 60), app.debugDescription)
        snap("10-signed-out-elsewhere")
        let first = try await ask("show")
        XCTAssertTrue(first.contains("AccessEnded"), first)
        XCTAssertTrue(first.contains("Forgotten"), first)
        tap("Done")
        close()

        // The server goes back to its backup, in which the others still have access. The app notices, and the user ends it again.
        _ = try await ask("restore")
        // An AI agent uses that before the user has seen it.
        _ = try await ask("propose/Meanwhile")
        comeBack()
        XCTAssertTrue(text("Please sign in again").waitForExistence(timeout: 40), app.debugDescription)
        snap("10d-sign-in-again")
        tap("Please sign in again")
        tap("Sign in")
        XCTAssertTrue(app.staticTexts["Our server was restored from a backup"].waitForExistence(timeout: 60), app.debugDescription)
        snap("10e-server-restored")
        tap("Sign out everywhere else")
        XCTAssertTrue(app.staticTexts["You are signed out everywhere else"].waitForExistence(timeout: 90), app.debugDescription)
        // Nothing of it counts until the user keeps it.
        tap("Look at it")
        snap("10f-late-entries")
        tap("Meanwhile")
        XCTAssertTrue(app.buttons["Keep"].waitForExistence(timeout: 20))
        snap("10g-late-entry")
        tap("Keep")
        XCTAssertTrue(app.buttons["Keep"].waitForNonExistence(timeout: 20))
        app.navigationBars.buttons.firstMatch.tap()
        tap("Done")
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 40), app.debugDescription)
        XCTAssertFalse(text("Please sign in again").exists)

        // It was not lost after all. It signs in again, and its change arrives here.
        _ = try await ask("again")
        comeBack()
        tab("Records")
        tap("Conditions")
        XCTAssertTrue(text("Forgotten").waitForExistence(timeout: 30))
        XCTAssertTrue(text("Meanwhile").exists)

        // Now the other way round: this phone is signed out by the other one, and its last note must survive.
        let lost = try await ask("elsewhere")
        XCTAssertEqual(lost, "0")
        tab("Home")
        button("How do I feel?").tap()
        tap("Test headache")
        tap("8 of 10")
        XCTAssertTrue(app.buttons["Undo"].waitForExistence(timeout: 10))
        tap("Done")
        XCTAssertTrue(text("Please sign in again").waitForExistence(timeout: 40), app.debugDescription)
        snap("10b-access-ended")
        tap("Please sign in again")
        tap("Sign in")
        try await until("the note made without access arrives") { try await self.ask("show").contains("\"severity\":8") }
        tab("Home")
        XCTAssertFalse(text("Please sign in again").exists)

        // Deleting the account, and keeping it after all.
        tap("Settings")
        tap("Account")
        tap("Delete account")
        tap("Delete account")
        XCTAssertTrue(app.buttons["Keep my account"].waitForExistence(timeout: 60), app.debugDescription)
        snap("10c-closing")
        let closing = try await ask("show")
        XCTAssertTrue(closing.contains("Closing"), closing)
        tap("Keep my account")
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 40), app.debugDescription)
        let kept = try await ask("show")
        XCTAssertTrue(kept.contains("state Open"), kept)

        // This one still opens after a restart, without a passkey.
        app.terminate()
        app.launch()
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 40))
        tab("Records")
        tap("Medicines")
        XCTAssertTrue(text("Testafen").waitForExistence(timeout: 10))

        // Signing out leaves nothing. Then a new account, with a passkey that shows its key only when it is used.
        tab("Home")
        tap("Settings")
        tap("Account")
        tap("Sign out")
        tap("Sign out")
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 40), app.debugDescription)
        app.terminate()
        app.launchArguments = ["-server", server, "-debug-passkey", "second", "-debug-passkey-kind", "at-sign-in"]
        app.launch()
        tap("Create an account")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["One more time, to unlock your records"].waitForExistence(timeout: 40), app.debugDescription)
        tap("Continue")
        XCTAssertTrue(app.staticTexts["Scan your first document"].waitForExistence(timeout: 40), app.debugDescription)
        tap("Later")
        XCTAssertTrue(button("Scan a document").waitForExistence(timeout: 20))
        XCTAssertFalse(text("Testafen").exists)
        snap("11-new-account")

        // A passkey that never shows its key makes no account.
        tap("Settings")
        tap("Account")
        tap("Sign out")
        tap("Sign out")
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 40))
        app.terminate()
        app.launchArguments = ["-server", server, "-debug-passkey", "third", "-debug-passkey-kind", "never"]
        app.launch()
        tap("Create an account")
        tap("Continue")
        XCTAssertTrue(text("This passkey cannot protect your records").waitForExistence(timeout: 40), app.debugDescription)
        snap("12-unsuitable")
        app.alerts.buttons.firstMatch.tap()

        // One that shows it at once needs one prompt. This server takes only 5 entries a day: the rest waits, and the app says so.
        app.terminate()
        let small = try await ask("small")
        app.launchArguments = ["-server", small, "-debug-passkey", "fourth"]
        app.launch()
        tap("Create an account")
        tap("Continue")
        XCTAssertTrue(app.staticTexts["Scan your first document"].waitForExistence(timeout: 40), app.debugDescription)
        tap("Later")
        for name in ["Headache", "Cough", "Pain", "Fever"] {
            button("How do I feel?").tap()
            tap(name)
            tap("3 of 10")
            XCTAssertTrue(app.buttons["Undo"].waitForExistence(timeout: 10))
            tap("Done")
        }
        comeBack()
        XCTAssertTrue(text("Your latest changes are only on this phone.").waitForExistence(timeout: 40), app.debugDescription)
        XCTAssertTrue(text("tomorrow").exists)
        snap("13-daily-limit")
    }

    /// What was on the screen when it stopped.
    override func record(_ issue: XCTIssue) {
        if let folder = ProcessInfo.processInfo.environment["SCREENS"] { try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: folder).appendingPathComponent("failure.png")) }
        super.record(issue)
    }

    // MARK: Help

    @MainActor private func ask(_ path: String) async throws -> String {
        var request = URLRequest(url: try XCTUnwrap(URL(string: host + "/" + path)))
        request.timeoutInterval = 60
        let (data, response) = try await URLSession.shared.data(for: request)
        let text = String(decoding: data, as: UTF8.self)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, "\(path.prefix(8)): \(text)")
        return text
    }

    @MainActor private func until(_ what: String, _ isTrue: @MainActor () async throws -> Bool) async throws {
        for _ in 0..<20 {
            if try await isTrue() { return }
            try await Task.sleep(nanoseconds: 1_000_000_000)
        }
        XCTFail(what)
    }

    @MainActor private func find(_ element: XCUIElement) {
        for _ in 0..<10 where !(element.exists && element.isHittable) { app.swipeUp(velocity: .slow) }
        XCTAssertTrue(element.exists, element.debugDescription)
    }
    /// Closes the settings.
    @MainActor private func close() {
        for _ in 0..<3 {
            if app.buttons["Done"].firstMatch.exists { app.buttons["Done"].firstMatch.tap(); return }
            app.navigationBars.buttons.firstMatch.tap()
        }
    }
    @MainActor private func text(_ part: String) -> XCUIElement { app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch }
    @MainActor private func button(_ start: String) -> XCUIElement { app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", start)).firstMatch }
    @MainActor private func tab(_ name: String) {
        // The second tap goes back to the first screen of the tab.
        app.tabBars.buttons[name].tap()
        app.tabBars.buttons[name].tap()
    }
    @MainActor private func comeBack() {
        XCUIDevice.shared.press(.home)
        app.activate()
    }
    /// The question of iOS about the reminders.
    @MainActor private func allow() {
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let yes = system.alerts.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Allow'")).firstMatch
        XCTAssertTrue(yes.waitForExistence(timeout: 20))
        // iOS ignores a tap that comes while the question is still opening.
        for _ in 0..<5 where yes.exists {
            Thread.sleep(forTimeInterval: 1)
            if yes.exists { yes.tap() }
            if yes.waitForNonExistence(timeout: 4) { return }
        }
    }

    @MainActor private func tap(_ label: String, line: UInt = #line) {
        let matches = app.descendants(matching: .any).matching(NSPredicate(format: "(label == %@ OR label BEGINSWITH %@) AND elementType IN {9, 48, 75}", label, label + ","))
        _ = matches.firstMatch.waitForExistence(timeout: 10)
        for _ in 0..<10 {
            if let found = matches.allElementsBoundByIndex.first(where: { $0.isHittable && $0.isEnabled }) { return found.tap() }
            app.swipeUp(velocity: .slow)
        }
        XCTFail("\(label) is not on the screen", line: line)
    }

    @MainActor private func snap(_ name: String) {
        Thread.sleep(forTimeInterval: 0.8)
        guard let folder = ProcessInfo.processInfo.environment["SCREENS"] else { return }
        XCTAssertNoThrow(try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name + ".png")))
    }
}
