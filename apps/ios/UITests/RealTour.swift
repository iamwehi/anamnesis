import XCTest

/// The real app with a real server on this Mac: joins as the second device, syncs both ways, and replaces the keys after
/// a theft. `scripts/e2e.sh` starts the server (e2e/) and runs this. Passkeys are not covered: they need a public domain.
final class RealTour: XCTestCase {
    private var app: XCUIApplication!
    private var host = ""

    @MainActor func testJoinSyncAndReplaceKeys() async throws {
        continueAfterFailure = false
        guard let host = ProcessInfo.processInfo.environment["E2E_HOST"] else { throw XCTSkip("Only for scripts/e2e.sh") }
        self.host = host
        app = XCUIApplication()
        app.launch()

        // The real core opened its database and the Keychain, or this screen would not come.
        XCTAssertTrue(app.buttons["Create an account"].waitForExistence(timeout: 30))
        snap("1-welcome")
        app.buttons["Server"].tap()
        let address = app.textFields.firstMatch
        replace(address, with: try await ask("server"))
        app.buttons["Save"].tap()

        // Join
        tap("Add this device with another one")
        let code = app.staticTexts.matching(NSPredicate(format: "label MATCHES %@", "[A-Z0-9]{4}(-[A-Z0-9]{4})+")).firstMatch
        XCTAssertTrue(code.waitForExistence(timeout: 20), app.debugDescription)
        snap("2-code")
        let words = try await ask("approve/" + code.label).split(whereSeparator: { " -".contains($0) })
        XCTAssertEqual(words.count, 6)
        XCTAssertTrue(app.buttons["They match"].waitForExistence(timeout: 30))
        let shown = app.descendants(matching: .any).allElementsBoundByIndex.map(\.label).joined(separator: " ")
        for (index, word) in words.enumerated() { XCTAssertTrue(shown.contains("\(index + 1). \(word)"), "word \(index + 1) differs") }
        snap("3-words")
        app.buttons["They match"].tap()

        // The records of the first device are here, and a dose logged here arrives there.
        XCTAssertTrue(app.staticTexts["Testafen"].firstMatch.waitForExistence(timeout: 40))
        snap("4-today")
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Take'")).firstMatch.tap()
        try await until("the dose arrives at the first device") { try await self.ask("show").contains("\"taken\"") }

        // A suggestion of the agent and a record of the other device arrive after coming back.
        _ = try await ask("propose/Suggested")
        _ = try await ask("write/Stranger")
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Suggestions to check: 1'")).firstMatch.waitForExistence(timeout: 30))
        snap("5-suggestion")

        // The first device was stolen.
        tap("Settings")
        tap("A device was lost or stolen")
        snap("6-stolen")
        tap("Continue")
        tap("I have my recovery words")
        let field = app.descendants(matching: .any).matching(NSPredicate(format: "elementType IN {49, 52} AND isHittable == true")).firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText(try await ask("words"))
        snap("7-old-words")
        tap("Freeze my account")
        XCTAssertTrue(app.buttons["I wrote them down"].waitForExistence(timeout: 40))
        snap("8-new-words")

        // Closing the app here must bring back the same words.
        let before = newWords()
        XCTAssertEqual(before.count, 24)
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["I wrote them down"].waitForExistence(timeout: 30))
        let new = newWords()
        XCTAssertEqual(new, before)
        tap("I wrote them down")
        XCTAssertTrue(app.textFields.firstMatch.waitForExistence(timeout: 5))
        for field in app.textFields.allElementsBoundByIndex {
            let label = field.placeholderValue?.isEmpty == false ? field.placeholderValue! : field.label
            let number = try XCTUnwrap(Int(label.filter(\.isNumber)))
            field.tap()
            field.typeText(try XCTUnwrap(new[number]))
        }
        tap("Replace the keys")
        XCTAssertTrue(app.staticTexts["The keys are replaced"].waitForExistence(timeout: 60))
        snap("9-replaced")
        tap("I destroyed the old words")
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'First device'")).firstMatch.waitForExistence(timeout: 5))
        snap("10-reconnect")
        tap("Continue")
        tap("Skip for now")
        tap("Look now")
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Stranger'")).firstMatch.waitForExistence(timeout: 20), app.debugDescription)
        snap("11-review")
        app.navigationBars.buttons.firstMatch.tap()
        tap("Done")
        XCTAssertTrue(app.staticTexts["Testafen"].firstMatch.waitForExistence(timeout: 30))
        snap("12-after")

        // The stolen device is shut out, and this one still opens after a restart.
        let first = try await ask("show")
        XCTAssertTrue(first.contains("AccessEnded"), first)
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["Testafen"].firstMatch.waitForExistence(timeout: 30))
    }

    // MARK: Help

    private func ask(_ path: String) async throws -> String {
        var request = URLRequest(url: try XCTUnwrap(URL(string: host + "/" + path)))
        request.timeoutInterval = 60
        let (data, response) = try await URLSession.shared.data(for: request)
        let text = String(decoding: data, as: UTF8.self)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, "\(path.prefix(8)): \(text)")
        return text
    }

    private func until(_ what: String, _ isTrue: () async throws -> Bool) async throws {
        for _ in 0..<20 {
            if try await isTrue() { return }
            try await Task.sleep(nanoseconds: 1_000_000_000)
        }
        XCTFail(what)
    }

    /// The numbered words on the screen, by number. Scrolls, because not all fit.
    @MainActor private func newWords() -> [Int: String] {
        var found: [Int: String] = [:]
        for _ in 0..<8 {
            for text in app.descendants(matching: .any).matching(NSPredicate(format: "label MATCHES %@", "[0-9]{1,2}[,.]? [a-z]+")).allElementsBoundByIndex.map(\.label) {
                let parts = text.split(whereSeparator: { ",. ".contains($0) })
                if let number = Int(parts[0]) { found[number] = String(parts[1]) }
            }
            if found.count == 24 { break }
            app.swipeUp(velocity: .slow)
        }
        return found
    }

    @MainActor private func replace(_ field: XCUIElement, with text: String) {
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.5)).tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: ((field.value as? String) ?? "").count) + text)
    }

    @MainActor private func tap(_ label: String, line: UInt = #line) {
        let matches = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@ AND elementType IN {9, 48, 75}", label))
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
