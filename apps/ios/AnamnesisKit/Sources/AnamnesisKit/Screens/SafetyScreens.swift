import AnamnesisCore
import SwiftUI

// For people who are frightened or in a hurry: one step on each page, plain words, and what cannot be undone first.

/// One step: a heading, a little text, and the buttons at the bottom.
struct StepPage<Content: View, Actions: View>: View {
    let title: LocalizedStringKey
    let symbol: String
    var tint: Color = .accentColor
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        ActionPage {
            VStack(alignment: .leading, spacing: 20) {
                Image(systemName: symbol).font(.system(size: 44)).foregroundStyle(tint).accessibilityHidden(true)
                Text(title).font(.title.bold()).accessibilityAddTraits(.isHeader)
                content()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(24).readableWidth()
        } actions: { actions() }
        .inlineTitle()
    }
}

private struct Wide: View {
    let title: LocalizedStringKey
    init(_ title: LocalizedStringKey) { self.title = title }
    var body: some View { Text(title).frame(maxWidth: .infinity) }
}

/// All the words in one field.
private struct WordsField: View {
    @Binding var words: String
    var body: some View {
        TextField("Recovery words", text: $words, axis: .vertical).lineLimit(3...8).plainTyping().privacySensitive()
            .padding(12).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 10))
        Text("Type all the words in order, with spaces between them.").font(.subheadline).foregroundStyle(.secondary)
    }
}

// MARK: What the server says about the account

/// Shown on Today, above everything else.
struct StandingNotice: View {
    let standing: AppModel.Standing

    static func title(_ standing: AppModel.Standing) -> LocalizedStringKey {
        switch standing {
        case .normal: ""
        case .accessEnded: "This device is no longer in your account"
        case .frozen: "Your account is frozen"
        case .closing(let date?): "Your account will be deleted on \(date.formatted(date: .long, time: .omitted))"
        case .closing(nil): "Your account is being deleted"
        case .logChanged: "The server shows a different history"
        }
    }

    var body: some View {
        NavigationLink(value: Route.standing) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(Self.title(standing)).font(.headline)
                    Text("Your records are still on this device. See what to do.").font(.subheadline).foregroundStyle(.secondary)
                }
            } icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
        }
    }
}

/// Explains the state and offers the way out. It never erases anything by itself.
struct StandingScreen: View {
    /// With records the user can leave this page and go on using the app.
    var hasRecords = true
    @Environment(AppModel.self) private var model
    @State private var sheet: Sheet?
    @State private var asksSignOut = false

    private enum Sheet: String, Identifiable { case join, words, stolen, keep, deleteNow; var id: String { rawValue } }

    var body: some View {
        List {
            Section {
                Label(StandingNotice.title(model.standing), systemImage: "exclamationmark.triangle").font(.headline)
                Text(explanation)
                if hasRecords { Text("Your records stay on this device. You can read them and add to them.") }
            }
            switch model.standing {
            case .normal: EmptyView()
            case .accessEnded, .logChanged: joinAgain
            case .frozen:
                Section {
                    Button("Replace the keys here", systemImage: "key") { sheet = .stolen }
                } header: { Text("If you did not freeze it, or cannot finish on the other device") } footer: { Text("You need your recovery words.") }
                Section { again } header: { Text("If you finished on the other device") }
            case .closing:
                Section { Button("Someone else did this", systemImage: "exclamationmark.shield") { sheet = .stolen } } footer: { Text("Replaces all keys and keeps the account. You need your recovery words.") }
                Section { Button("I changed my mind", systemImage: "arrow.uturn.backward") { sheet = .keep } } footer: { Text("Only if all your devices are with you. You need your recovery words.") }
                Section { Button("Delete it now", role: .destructive) { sheet = .deleteNow } }
            }
            if !hasRecords {
                Section { Button("Sign out", role: .destructive) { asksSignOut = true } }
            }
        }
        .insetGroups()
        .navigationTitle("Your account")
        .inlineTitle()
        .sheet(item: $sheet) { sheet in
            switch sheet {
            case .join: JoinScreen()
            case .words: RecoveryUnlockScreen()
            case .stolen: StolenDeviceFlow()
            case .keep: ClosingWordsSheet(deletes: false)
            case .deleteNow: ClosingWordsSheet(deletes: true)
            }
        }
        .confirmationDialog("Sign out of this device?", isPresented: $asksSignOut, titleVisibility: .visible) {
            Button("Sign out", role: .destructive) { model.run(withoutCore: { try await model.signOutAndErase() }) }
        }
        .task { if [.accessEnded, .logChanged].contains(model.standing), await model.hasPendingJoin() { sheet = .join } }
    }

    @ViewBuilder private var again: some View {
        Button("Add this device again", systemImage: "qrcode") { sheet = .join }
        Button("Open it with recovery words", systemImage: "list.number") { sheet = .words }
    }

    @ViewBuilder private var joinAgain: some View {
        Section { again } footer: { Text("Changes that were not uploaded move over once the words on both devices match.") }
        Section { Button("A device was lost or stolen", systemImage: "exclamationmark.shield") { sheet = .stolen } }
    }

    private var explanation: LocalizedStringKey {
        switch model.standing {
        case .normal: ""
        case .accessEnded: "It was removed, or all keys were replaced. Nothing new is sent or received until you add it again."
        case .frozen: "Someone used your recovery words to freeze it. No device can sync until the keys are replaced."
        case .closing: "Someone asked to delete it, and no device can sync. Until that date it can still be saved with the recovery words."
        case .logChanged: "Something this device saw before is missing or different on the server. This can happen after a server fault, or when someone tampers with it. Nothing new is accepted here until you add this device again."
        }
    }
}

/// Cancels a deletion, or makes it immediate.
private struct ClosingWordsSheet: View {
    let deletes: Bool
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var words = ""

    var body: some View {
        NavigationStack {
            StepPage(title: deletes ? "Delete the account now?" : "Keep the account", symbol: deletes ? "trash" : "arrow.uturn.backward", tint: deletes ? .red : .accentColor) {
                Text(deletes ? "Everything is erased from the server and from this device at once. Nobody can bring it back." : "The deletion is cancelled and all your devices work again. If a device was stolen, do not do this: go back and choose “Someone else did this”.")
                WordsField(words: $words)
            } actions: {
                AsyncButton(role: deletes ? .destructive : nil) {
                    if deletes { try await model.deleteAccountNow(words: words) } else { try await model.cancelDeletion(words: words) }
                    words = ""
                    dismiss()
                } label: { Wide(deletes ? "Erase everything now" : "Keep my account") }
                    .buttonStyle(.borderedProminent).disabled(RecoveryWords.split(words).count < 2)
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

// MARK: A lost or stolen device

/// Up to the moment the account is frozen. `ReplacingScreen` takes over the whole screen from there.
struct StolenDeviceFlow: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            StepPage(title: "A device was lost or stolen", symbol: "exclamationmark.shield", tint: .orange) {
                Text("What cannot be undone: whoever has it may already have copied everything it could read.").font(.headline)
                Text("What you can do now: lock them out of everything from this moment on. It takes about five minutes.")
            } actions: {
                NavigationLink { Preparation(cancel: { dismiss() }) } label: { Wide("Continue") }.buttonStyle(.borderedProminent)
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .interactiveDismissDisabled()
    }

    private struct Preparation: View {
        let cancel: () -> Void
        var body: some View {
            StepPage(title: "What will happen", symbol: "list.bullet") {
                VStack(alignment: .leading, spacing: 16) {
                    Label("Your account is frozen for every device.", systemImage: "snowflake")
                    Label("You get new recovery words. Have paper and a pen ready.", systemImage: "pencil.and.list.clipboard")
                    Label("Your other devices and your agents must be added again.", systemImage: "laptopcomputer.and.iphone")
                    Label("All passkeys stop working. You can make a new one at the end.", systemImage: "person.badge.key")
                }
                Text("You need your recovery words for this.").font(.headline)
            } actions: {
                NavigationLink { OldWords() } label: { Wide("I have my recovery words") }.buttonStyle(.borderedProminent)
                NavigationLink { WithoutWords(done: cancel) } label: { Wide("I don’t have them") }.buttonStyle(.bordered)
            }
        }
    }

    private struct OldWords: View {
        @Environment(AppModel.self) private var model
        @State private var words = ""
        var body: some View {
            StepPage(title: "Type your recovery words", symbol: "list.number") {
                WordsField(words: $words)
            } actions: {
                AsyncButton {
                    try await model.beginReplacement(oldWords: words)
                    words = ""
                } label: { Wide("Freeze my account") }
                    .buttonStyle(.borderedProminent).disabled(RecoveryWords.split(words).count < 2)
            }
        }
    }

    private struct WithoutWords: View {
        let done: () -> Void
        var body: some View {
            StepPage(title: "Without the recovery words", symbol: "questionmark.circle", tint: .orange) {
                Text("Anamnesis cannot tell you apart from the thief, so the keys cannot be replaced.")
                Text("Do this now: open Settings, then Devices and agents, and remove the lost device and everything there that you do not know.").font(.headline)
                Text("Someone who used the device while it was unlocked may still find a way in. The safest step after that is to delete this account and start a new one.")
            } actions: {
                Button(action: done) { Wide("Close") }.buttonStyle(.borderedProminent)
            }
        }
    }
}

/// The account is frozen. New words, their check, and then the replacement. Comes back here after a restart.
struct ReplacingScreen: View {
    let pending: PendingReplacement
    @Environment(AppModel.self) private var model
    @State private var asksStop = false

    var body: some View {
        if pending.sent { NavigationStack { Sending() } } else {
            RecoveryWordsScreen(words: pending.newWords, title: "New recovery words", intro: "Your account is frozen. Write these new words on paper, in this order. Keep the old words too until this is done.", doneLabel: "Replace the keys") {
                try await model.finishReplacement()
            } extra: {
                Button("Stop and unfreeze") { asksStop = true }
                    .confirmationDialog("Stop and unfreeze the account?", isPresented: $asksStop, titleVisibility: .visible) {
                        Button("Unfreeze", role: .destructive) { model.run(withoutCore: { try await model.cancelReplacement() }) }
                    } message: { Text("Whoever has the lost device can then use your account again. The new words are not valid: destroy them.") }
            }
        }
    }

    /// Sent, but the answer did not arrive. It may have worked, so it can only be finished.
    private struct Sending: View {
        @Environment(AppModel.self) private var model
        var body: some View {
            StepPage(title: "Almost done", symbol: "key") {
                Text("The new keys were sent, but the answer did not arrive. Connect to the internet and try again. Nothing is lost.")
                Text("Keep both sets of recovery words until this is done.").font(.headline)
            } actions: {
                AsyncButton { try await model.finishReplacement() } label: { Wide("Try again") }.buttonStyle(.borderedProminent)
            }
        }
    }
}

/// After the replacement: destroy the old words, connect again, clean up passkeys, look at what changed.
struct ReplacedScreen: View {
    let reconnect: Reconnect

    var body: some View {
        NavigationStack {
            StepPage(title: "The keys are replaced", symbol: "checkmark.shield", tint: .green) {
                Text("The lost device is locked out. Your record is open here.")
                Text("Destroy the old recovery words now. Only the new ones are valid, and using the old ones could lead you back to the old account.").font(.headline)
            } actions: {
                NavigationLink { Others(reconnect: reconnect) } label: { Wide("I destroyed the old words") }.buttonStyle(.borderedProminent)
            }
            .routes()
        }
    }

    private struct Others: View {
        let reconnect: Reconnect
        var body: some View {
            StepPage(title: "Your other devices and agents", symbol: "laptopcomputer.and.iphone") {
                Text("These need to be added again. Leave out the lost one. You can do this later: the list stays on the Today page.")
                ReconnectList(reconnect: reconnect)
            } actions: {
                NavigationLink { Passkeys() } label: { Wide("Continue") }.buttonStyle(.borderedProminent)
            }
        }
    }

    private struct Passkeys: View {
        @Environment(AppModel.self) private var model
        @State private var isRemoved = false
        @State private var isAdded = false
        var body: some View {
            StepPage(title: "Before you make a new passkey", symbol: "person.badge.key") {
                Text("Passkeys are copied to every device in your Apple, Google or password-manager account. The lost device may still be in it.")
                Text("Remove the lost device there first, and delete the old Anamnesis passkeys.").font(.headline)
                Toggle("I removed the lost device from those accounts", isOn: $isRemoved)
                if isAdded { Label("The passkey was added", systemImage: "checkmark.circle.fill").foregroundStyle(.green) }
            } actions: {
                if !isAdded {
                    AsyncButton {
                        _ = try await model.addPasskey()
                        isAdded = true
                    } label: { Wide("Make a new passkey") }.buttonStyle(.bordered).disabled(!isRemoved)
                }
                NavigationLink { Changes() } label: { Wide(isAdded ? "Continue" : "Skip for now") }.buttonStyle(.borderedProminent)
            }
        }
    }

    private struct Changes: View {
        @Environment(AppModel.self) private var model
        var body: some View {
            StepPage(title: "Check what was changed", symbol: "doc.text.magnifyingglass") {
                Text("You can look at everything the removed devices wrote or deleted, and bring back earlier versions. It stays available under Devices and agents.")
            } actions: {
                NavigationLink { TheftReviewScreen() } label: { Wide("Look now") }.buttonStyle(.bordered)
                AsyncButton { try await model.finishedReconnecting(all: false) } label: { Wide("Done") }.buttonStyle(.borderedProminent)
            }
        }
    }
}

struct ReconnectList: View {
    let reconnect: Reconnect

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if reconnect.devices.isEmpty, reconnect.agents.isEmpty { Text("There are none.").foregroundStyle(.secondary) }
            ForEach(reconnect.devices, id: \.id) { item($0, "On it, choose “Add this device again”. Then scan its code here, under Devices and agents.") }
            ForEach(reconnect.agents, id: \.id) { item($0, "Run its connect command again, then scan or type its code here.") }
        }
    }

    private func item(_ principal: Principal, _ text: LocalizedStringKey) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: principal.name).font(.headline)
                Text(text).font(.subheadline).foregroundStyle(.secondary)
            }
        } icon: { Image(systemName: principal.symbol) }
            .accessibilityElement(children: .combine)
    }
}

/// The same list later, from the Today page.
struct ReconnectScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var isApproving = false

    var body: some View {
        List {
            if let reconnect = model.reconnect {
                Section { ReconnectList(reconnect: reconnect) }
                Section {
                    Button("Add a device or agent", systemImage: "qrcode.viewfinder") { isApproving = true }
                    AsyncButton("Everything is connected") {
                        try await model.finishedReconnecting(all: true)
                        dismiss()
                    }
                }
            }
            if model.hasOldAccount { OldAccountSection() }
        }
        .insetGroups()
        .navigationTitle("Connect again")
        .inlineTitle()
        .sheet(isPresented: $isApproving) { ApproveSheet() }
    }
}

// MARK: Review after a theft

struct TheftReviewScreen: View {
    @State private var chosen: String?
    @State private var since = Day.adding(-7, to: .now)
    private struct Content: Sendable { var devices: [Principal]; var items: [ReviewItem]; var titles: [String: String] }

    var body: some View {
        let chosen = chosen, since = Day.calendar(.current).startOfDay(for: since)
        Loaded("\(chosen ?? "")/\(since.timestamp)") { core in
            let devices = try await core.removedDevices()
            guard let device = devices.first(where: { $0.id == chosen }) ?? devices.first else { return Content(devices: [], items: [], titles: [:]) }
            let items = try await core.changesBy(principal: device.id, since: since.timestamp)
            var bodies: [RecordBody] = []
            for case .wrote(let version, let before, _) in items.map(\.change) { bodies += [version.body] + (before.map { [$0.body] } ?? []) }
            return Content(devices: devices, items: items, titles: try await core.linked(bodies).mapValues(\.title))
        } content: { data in
            List {
                if data.devices.isEmpty {
                    ContentUnavailableView("No removed device wrote anything", systemImage: "checkmark.circle")
                } else {
                    Section {
                        Picker("Device", selection: Binding(get: { chosen ?? data.devices[0].id }, set: { self.chosen = $0 })) {
                            ForEach(data.devices, id: \.id) { Text(verbatim: $0.name).tag($0.id) }
                        }
                        DatePicker("Since", selection: $since, in: ...Date.now, displayedComponents: .date)
                    } footer: {
                        Text("Choose a day before the device was lost. Some of these changes may be your own. The times come from the server.")
                    }
                    if data.items.isEmpty { Section { Text("Nothing was changed since then.").foregroundStyle(.secondary) } }
                    ForEach(Array(data.items.enumerated()), id: \.offset) { ReviewItemSection(item: $0.element, names: data.titles) }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Changes to check")
        .inlineTitle()
    }
}

private struct ReviewItemSection: View {
    let item: ReviewItem
    let names: [String: String]
    @Environment(AppModel.self) private var model

    var body: some View {
        Section {
            switch item.change {
            case .deleted:
                Label("A record was deleted. It cannot be brought back.", systemImage: "trash")
            case .wrote(let version, let before, let current):
                ForEach(FieldChange.compare(old: before?.body, new: version.body, names: names).filter(\.isChanged)) { change in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(change.label).font(.subheadline).foregroundStyle(.secondary)
                        if let old = change.old { Text("Before: \(old)") }
                        Text("Now: \(change.new ?? String(localized: "Empty"))")
                    }
                    .accessibilityElement(children: .combine)
                }
                if !current { Text("Someone changed this again later.").foregroundStyle(.secondary) } else if let before {
                    AsyncButton("Bring back the earlier version") {
                        _ = try await model.core.restoreVersion(record: item.record, versionId: before.envelope.versionId, baseVersionId: version.envelope.versionId)
                    }
                }
                NavigationLink(value: Route(version)) { Text(before == nil ? "Open this new record" : "Open the record") }
            }
        } header: {
            switch item.change {
            case .deleted: Text("Deleted")
            case .wrote(let version, let before, _): Text(before == nil ? "New: \(version.title)" : "Changed: \(version.title)")
            }
        } footer: {
            if let at = item.at { Text(Date(timestamp: at), format: .dateTime.day().month().year().hour().minute()) } else { Text("Time unknown") }
        }
    }
}

// MARK: New recovery words in a new account

struct MoveFlow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var isStolen = false

    var body: some View {
        NavigationStack {
            StepPage(title: "Get new recovery words", symbol: "list.number") {
                Text("For when you lost the words, and all your devices are still with you.")
                VStack(alignment: .leading, spacing: 16) {
                    Label("Anamnesis makes a new account with new words and copies everything to it, with all dates and files.", systemImage: "doc.on.doc")
                    Label("Your other devices and your agents must be added again.", systemImage: "laptopcomputer.and.iphone")
                    Label("Your old account keeps working until the copy is complete. You decide at the end if it is deleted.", systemImage: "archivebox")
                }
                Text("This does not lock out a thief.").font(.headline)
                Button("A device was lost or stolen") { isStolen = true }
            } actions: {
                AsyncButton { try await model.beginMove() } label: { Wide("Create a new passkey") }.buttonStyle(.borderedProminent)
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .sheet(isPresented: $isStolen) { StolenDeviceFlow() }
        }
    }
}

/// The new words first, then the copy. Comes back here after a restart.
struct MovingScreen: View {
    let pending: PendingMove
    @State private var isChecked = false

    var body: some View {
        if let words = pending.newWords, !isChecked {
            RecoveryWordsScreen(words: words, title: "New recovery words", intro: "Write these words on paper, in this order. They open your new account.", doneLabel: "Start copying") { isChecked = true } extra: { StopMoving() }
        } else { NavigationStack { Copying() } }
    }

    private struct StopMoving: View {
        @Environment(AppModel.self) private var model
        @State private var asks = false
        var body: some View {
            Button("Stop and keep the old account") { asks = true }
                .confirmationDialog("Stop copying?", isPresented: $asks, titleVisibility: .visible) {
                    Button("Stop", role: .destructive) { model.run(withoutCore: { try await model.abandonMove() }) }
                } message: { Text("The unfinished copy is deleted. Your old account was not changed. The new words are not valid: destroy them.") }
        }
    }

    private struct Copying: View {
        @Environment(AppModel.self) private var model
        @State private var progress = (done: 0, total: 0)
        @State private var problem: Problem?
        @State private var attempt = 0

        var body: some View {
            StepPage(title: "Copying your record", symbol: "doc.on.doc") {
                if let problem {
                    Text(verbatim: problem.message)
                    Text("What was copied is kept. Try again to go on from there.")
                } else {
                    if progress.total > 0 {
                        ProgressView(value: Double(min(progress.done, progress.total)), total: Double(progress.total)) { Text("\(progress.done) of \(progress.total)").monospacedDigit() }
                    } else { ProgressView() }
                    Text("Keep the app open. If it is interrupted, it goes on where it stopped.")
                }
            } actions: {
                if problem != nil {
                    Button { problem = nil; attempt += 1 } label: { Wide("Try again") }.buttonStyle(.borderedProminent)
                    StopMoving()
                }
            }
            .task(id: attempt) {
                let (steps, report) = AsyncStream.makeStream(of: (Int, Int).self, bufferingPolicy: .bufferingNewest(1))
                let showing = Task { for await step in steps { progress = step } }
                defer { report.finish(); showing.cancel() }
                do { try await model.runMove { report.yield(($0, $1)) } } catch {
                    problem = Problem(error) ?? Problem(title: "", message: String(localized: "The copy was interrupted."))
                }
            }
        }
    }
}

struct MovedScreen: View {
    let result: MoveResult

    var body: some View {
        NavigationStack {
            StepPage(title: "Everything was copied", symbol: "checkmark.circle", tint: .green) {
                Text("This device now uses the new account. Destroy the old recovery words if you find them.")
                if !result.missingFiles.isEmpty {
                    Text("These documents have a file that could not be read in the old account either:").font(.headline)
                    ForEach(result.missingFiles, id: \.self) { Text(verbatim: "• " + $0) }
                }
            } actions: {
                NavigationLink { Others(reconnect: result.reconnect) } label: { Wide("Continue") }.buttonStyle(.borderedProminent)
            }
        }
    }

    private struct Others: View {
        let reconnect: Reconnect
        @Environment(AppModel.self) private var model
        var body: some View {
            StepPage(title: "Your other devices and agents", symbol: "laptopcomputer.and.iphone") {
                Text("These still use the old account. Add them again, then decide about the old account. You find both on the Today page.")
                ReconnectList(reconnect: reconnect)
            } actions: {
                AsyncButton { try await model.finishedReconnecting(all: false) } label: { Wide("Done") }.buttonStyle(.borderedProminent)
            }
        }
    }
}

private struct OldAccountSection: View {
    @Environment(AppModel.self) private var model
    @State private var asksDelete = false
    @State private var asksForget = false

    var body: some View {
        Section {
            Button("Delete the old account", role: .destructive) { asksDelete = true }
                .confirmationDialog("Delete the old account?", isPresented: $asksDelete, titleVisibility: .visible) {
                    Button("Delete the old account", role: .destructive) { model.run(withoutCore: { _ = try await model.deleteOldAccount() }) }
                } message: { Text("It closes for every device now and is erased after 7 days. Only its recovery words could stop that. Make sure that your other devices use the new account first.") }
            Button("Keep it on the server") { asksForget = true }
                .confirmationDialog("Keep the old account on the server?", isPresented: $asksForget, titleVisibility: .visible) {
                    Button("Keep it") { model.run(withoutCore: { try await model.forgetOldAccount() }) }
                } message: { Text("Its copy on this device is erased. Without its recovery words you may not be able to open or delete it later.") }
        } header: {
            Text("Your old account")
        } footer: {
            Text("It still holds a full copy of your record, encrypted.")
        }
    }
}

// MARK: Do you still have the words?

struct WordsCheckSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var words = ""
    @State private var isWrong = false
    @State private var isRight = false
    @State private var isLost = false

    var body: some View {
        NavigationStack {
            if isRight {
                StepPage(title: "Your words are right", symbol: "checkmark.circle", tint: .green) {
                    Text("Put the paper back in its safe place. Anamnesis asks again in six months.")
                } actions: { Button { dismiss() } label: { Wide("Done") }.buttonStyle(.borderedProminent) }
            } else {
                StepPage(title: "Do you still have your recovery words?", symbol: "list.number") {
                    Text("Type all of them from your paper. They are only checked on this device and are not stored.")
                    WordsField(words: $words)
                    if isWrong { Label("That does not match. Check the order and the spelling.", systemImage: "xmark.circle").foregroundStyle(.red) }
                } actions: {
                    AsyncButton {
                        isWrong = false
                        if try await model.checkWords(words) { words = ""; isRight = true } else {
                            isWrong = true
                            Platform.announce(String(localized: "That does not match."))
                        }
                    } label: { Wide("Check") }.buttonStyle(.borderedProminent).disabled(RecoveryWords.split(words).count < 2)
                    Button { isLost = true } label: { Wide("I lost them") }.buttonStyle(.bordered)
                }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Not now") { model.snoozeWordsCheck(); dismiss() } } }
                .sheet(isPresented: $isLost) { MoveFlow() }
            }
        }
    }
}

// MARK: Passkeys

struct PasskeysScreen: View {
    @Environment(AppModel.self) private var model
    @State private var removing: PasskeyInfo?
    @State private var addedPasskey: Bool?

    var body: some View {
        Loaded { try await $0.passkeys() } content: { passkeys in
            List {
                Section {
                    if passkeys.isEmpty { Text("There are no passkeys.").foregroundStyle(.secondary) }
                    ForEach(passkeys, id: \.id) { passkey in
                        row(passkey)
                            .swipeActions { Button("Remove", role: .destructive) { removing = passkey } }
                            .contextMenu { Button("Remove", systemImage: "trash", role: .destructive) { removing = passkey } }
                            .accessibilityActions { Button("Remove") { removing = passkey } }
                    }
                } footer: { Text("Swipe a passkey to remove it. If you do not know one of them, remove it.") }
                Section {
                    AsyncButton("Add a passkey") {
                        addedPasskey = try await model.addPasskey()
                        model.reload()
                    }
                }
            }
            .insetGroups()
            .confirmationDialog(removing.map { String(localized: "Remove \($0.name)?") } ?? "", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), titleVisibility: .visible, presenting: removing) { passkey in
                Button("Remove", role: .destructive) {
                    model.run {
                        try await $0.removePasskey(id: passkey.id)
                        model.reload()
                    }
                }
            } message: { _ in
                Text(passkeys.count == 1
                    ? "It is your last passkey. Without one, only your devices and your recovery words open your record. Whoever signed in with it is signed out."
                    : "Whoever signed in with it is signed out. Delete it in your password manager too.")
            }
        }
        .navigationTitle("Passkeys")
        .inlineTitle()
        .alert("The passkey was added", isPresented: Binding(get: { addedPasskey != nil }, set: { if !$0 { addedPasskey = nil } }), presenting: addedPasskey) { _ in
            Button("OK", role: .cancel) {}
        } message: { opens in
            Text(opens ? "It can sign you in and open your record on a new device." : "It can sign you in, but it cannot open your record on a new device. For that you still need another device or your recovery words.")
        }
    }

    private func row(_ passkey: PasskeyInfo) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: passkey.name).font(.headline)
                Text(passkey.unlocks ? "Signs in and opens your record" : "Signs in only").font(.subheadline)
                Text("Added \(Date(timestamp: passkey.createdAt).formatted(date: .abbreviated, time: .omitted))").font(.subheadline).foregroundStyle(.secondary)
                if let used = passkey.lastUsedAt { Text("Last used \(Date(timestamp: used).formatted(date: .abbreviated, time: .omitted))").font(.subheadline).foregroundStyle(.secondary) }
                else { Text("Never used").font(.subheadline).foregroundStyle(.secondary) }
            }
        } icon: { Image(systemName: "person.badge.key") }
            .accessibilityElement(children: .combine)
    }
}
