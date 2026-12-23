import AnamnesisCore
import SwiftUI

struct WelcomeScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isJoining = false
    @State private var isChoosingServer = false
    @State private var isExplaining = false

    var body: some View {
        NavigationStack {
            ActionPage {
                VStack(alignment: .leading, spacing: 28) {
                    Image(systemName: "heart.text.clipboard").font(.system(size: 60)).foregroundStyle(.tint).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Your health record, in your hands").font(.largeTitle.bold())
                        Text("Medicines, visits, results and symptoms in one place that only you can open.").font(.title3).foregroundStyle(.secondary)
                    }
                    VStack(alignment: .leading, spacing: 20) {
                        point("lock.shield", "Encrypted before it leaves this device", "The server stores data it cannot read.")
                        point("clock.arrow.circlepath", "Remembers why things changed", "Every change to a medicine keeps its date and its reason.")
                        point("person.badge.key", "No password", "You sign in with a passkey.")
                    }
                }
                .padding(.horizontal, 24).padding(.vertical, 32).readableWidth()
            } actions: {
                    Button { isExplaining = true } label: { Text("Create an account").frame(maxWidth: .infinity) }
                        .buttonStyle(.borderedProminent)
                    AsyncButton { try await model.signIn() } label: { Text("Sign in with a passkey").frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered)
                    Button("Add this device with another one") { isJoining = true }
                        .buttonStyle(.borderless).padding(.top, 4)
            }
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("Server", systemImage: "server.rack") { isChoosingServer = true }
                }
            }
            .sheet(isPresented: $isJoining) { JoinScreen() }
            .sheet(isPresented: $isChoosingServer) { ServerSheet() }
            .sheet(isPresented: $isExplaining) { SignUpSheet() }
            .task { if await model.hasPendingJoin() { isJoining = true } }
        }
    }

    private func point(_ symbol: String, _ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.headline)
                Text(text).foregroundStyle(.secondary)
            }
        } icon: {
            Image(systemName: symbol).font(.title2).foregroundStyle(.tint).frame(width: 36)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Says what losing the keys means before the account exists.
private struct SignUpSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Label("Your passkey signs you in. It is kept by your phone or password manager.", systemImage: "person.badge.key")
                    Label("Next you get recovery words. Write them on paper.", systemImage: "list.number")
                    Label("If you lose all your devices, your passkey and these words, nobody can open your record. Not even us.", systemImage: "exclamationmark.triangle")
                }
                Section {
                    AsyncButton { try await model.signUp() } label: { Text("Create a passkey").frame(maxWidth: .infinity) }
                        .buttonStyle(.borderedProminent).controlSize(.large).listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
                } footer: {
                    Text("Anamnesis keeps your record. It does not give medical advice.")
                }
            }
            .navigationTitle("Before you start")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}

struct ServerSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("https://", text: $text).keyboard(.url).textContentType(.URL)
                } header: {
                    Text("Server address")
                } footer: {
                    Text("Change this only if you run your own Anamnesis server. Passkeys work only with servers this copy of the app was built for.")
                }
                if model.settings.server != model.settings.defaultServer {
                    Button("Use the standard server") { text = model.settings.defaultServer.absoluteString }
                }
            }
            .navigationTitle("Server")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        guard let url = ServerAddress.parse(text) else { return }
                        dismiss()
                        Task { await model.use(server: url) }
                    }
                    .disabled(ServerAddress.parse(text) == nil)
                }
            }
            .onAppear { text = model.settings.server.absoluteString }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Shows new words, has some of them typed back, and then runs `done`.
struct RecoveryWordsScreen<Extra: View>: View {
    private let title: LocalizedStringKey
    private let intro: LocalizedStringKey
    private let doneLabel: LocalizedStringKey
    private let done: @MainActor () async throws -> Void
    private let extra: () -> Extra
    @State private var recovery: RecoveryWords
    @State private var isChecking = false

    init(words: String, title: LocalizedStringKey, intro: LocalizedStringKey, doneLabel: LocalizedStringKey, done: @escaping @MainActor () async throws -> Void, @ViewBuilder extra: @escaping () -> Extra) {
        self.title = title
        self.intro = intro
        self.doneLabel = doneLabel
        self.done = done
        self.extra = extra
        _recovery = State(initialValue: RecoveryWords(words))
    }

    var body: some View {
        NavigationStack {
            ActionPage {
                VStack(alignment: .leading, spacing: 24) {
                    Text(intro).font(.title3)
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 140), spacing: 12)], alignment: .leading, spacing: 12) {
                        ForEach(Array(recovery.words.enumerated()), id: \.offset) { index, word in
                            HStack(alignment: .firstTextBaseline) {
                                Text(verbatim: (index + 1).formatted()).foregroundStyle(.secondary).monospacedDigit()
                                Text(verbatim: word).fontWeight(.semibold)
                                Spacer(minLength: 0)
                            }
                            .padding(12).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 10))
                            .accessibilityElement(children: .combine)
                        }
                    }
                    .privacySensitive()
                    Label("The app shows them only now. It does not copy them, because other apps can read the clipboard. A screenshot may end up in your photo library and its backups.", systemImage: "info.circle")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                .padding(24).readableWidth()
            } actions: {
                    Button { isChecking = true } label: { Text("I wrote them down").frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent)
                    extra()
            }
            .navigationTitle(title)
            .inlineTitle()
            .navigationDestination(isPresented: $isChecking) { RecoveryCheckScreen(recovery: recovery, doneLabel: doneLabel, done: done) }
        }
    }
}

private struct RecoveryCheckScreen: View {
    let recovery: RecoveryWords
    let doneLabel: LocalizedStringKey
    let done: @MainActor () async throws -> Void
    @State private var answers: [Int: String] = [:]
    @State private var isWrong = false

    var body: some View {
        Form {
            Section {
                ForEach(recovery.asked, id: \.self) { index in
                    LabelledField("Word \(index + 1)") {
                        TextField("Word \(index + 1)", text: Binding(get: { answers[index] ?? "" }, set: { answers[index] = $0; isWrong = false })).plainTyping()
                    }
                }
            } footer: {
                if isWrong { Text("That does not match. Check your paper, or go back to see the words again.").foregroundStyle(.red) }
                else { Text("Type these words from your paper.") }
            }
            AsyncButton(doneLabel) {
                if recovery.matches(answers) { try await done() } else {
                    isWrong = true
                    Platform.announce(String(localized: "That does not match."))
                }
            }
            .disabled(recovery.asked.contains { (answers[$0] ?? "").isEmpty })
        }
        .formStyle(.grouped)
        .navigationTitle("Check your words")
        .inlineTitle()
    }
}

/// Signed in, but the keys are still closed.
struct LockedScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isJoining = false
    @State private var isRecovering = false
    @State private var isDeleting = false
    @State private var asksSignOut = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Text("You are signed in. Your record is encrypted, so this device needs its key once.")
                }
                Section("Open it with") {
                    Button { isJoining = true } label: {
                        Label { VStack(alignment: .leading) { Text("Another device"); Text("It scans a code shown here").font(.subheadline).foregroundStyle(.secondary) } } icon: { Image(systemName: "qrcode") }
                    }
                    Button { isRecovering = true } label: {
                        Label { VStack(alignment: .leading) { Text("Recovery words"); Text("The words you wrote on paper").font(.subheadline).foregroundStyle(.secondary) } } icon: { Image(systemName: "list.number") }
                    }
                    AsyncButton { try await model.signIn() } label: {
                        Label { VStack(alignment: .leading) { Text("A passkey"); Text("Try the passkey again, or use another one").font(.subheadline).foregroundStyle(.secondary) } } icon: { Image(systemName: "person.badge.key") }
                    }
                }
                Section {
                    Button("Sign out", role: .destructive) { asksSignOut = true }
                    Button("Delete my account", role: .destructive) { isDeleting = true }
                } footer: {
                    Text("If you lost your other devices and your recovery words, nobody can open this record again. You can still delete it.")
                }
            }
            .insetGroups()
            .navigationTitle("Open your record")
            .sheet(isPresented: $isJoining) { JoinScreen() }
            .sheet(isPresented: $isRecovering) { RecoveryUnlockScreen() }
            .sheet(isPresented: $isDeleting) { DeleteAccountSheet(usesPasskey: true) }
            .task { if await model.hasPendingJoin() { isJoining = true } }
            .confirmationDialog("Sign out of this device?", isPresented: $asksSignOut, titleVisibility: .visible) {
                Button("Sign out", role: .destructive) { model.run { _ in try await model.signOutAndErase() } }
            }
        }
    }
}

struct RecoveryUnlockScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var words = ""

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Recovery words", text: $words, axis: .vertical).lineLimit(3...8).plainTyping().privacySensitive()
                } footer: {
                    Text("Type all the words in order, with spaces between them.")
                }
                AsyncButton("Open my record") {
                    try await model.unlock(recoveryWords: words)
                    words = ""
                    dismiss()
                }
                .disabled(RecoveryWords.split(words).count < 2)
            }
            .formStyle(.grouped)
            .navigationTitle("Recovery words")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

/// Shows the QR code and waits until another device approves.
struct JoinScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var code: String?
    @State private var problem: Problem?
    @State private var attempt = 0
    @State private var isFinished = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 24) {
                    if let problem {
                        ContentUnavailableView {
                            Label(problem.title, systemImage: "exclamationmark.triangle")
                        } description: { Text(problem.message) } actions: {
                            Button("Get a new code") { attempt += 1 }.buttonStyle(.borderedProminent)
                        }
                    } else if let code {
                        if let image = QRCode.image(code) {
                            Image(decorative: image, scale: 1).interpolation(.none).resizable().scaledToFit()
                                .padding(16).background(.white, in: .rect(cornerRadius: 16)).frame(maxWidth: 320)
                                .accessibilityElement().accessibilityLabel("Code for your other device to scan").accessibilityAddTraits(.isImage)
                        }
                        // The same code, for when the camera does not work.
                        Text(verbatim: code).font(.title3.monospaced().bold()).multilineTextAlignment(.center).textSelection(.disabled)
                            .speechSpellsOutCharacters()
                        VStack(alignment: .leading, spacing: 12) {
                            Text("On a device that is already in your account:").font(.headline)
                            Text("1. Open Settings, then Devices and agents.")
                            Text("2. Choose Add a device or agent, then scan or type this code.")
                            Text("3. Come back here and compare the words both devices show.")
                        }
                        HStack(spacing: 12) { ProgressView(); Text("Waiting for your other device") }.foregroundStyle(.secondary)
                    } else {
                        ProgressView().padding(.top, 80)
                    }
                }
                .padding(24).readableWidth()
            }
            .navigationTitle("Add this device")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .task(id: attempt) {
                code = nil
                problem = nil
                do {
                    let core = try model.core
                    // A second try means the old code is of no use.
                    if attempt > 0 { try await core.cancelJoin() }
                    if let waiting = try await core.pendingJoin() { code = waiting } else { code = try await core.beginJoin() }
                    try await model.finishJoin { isFinished = true }
                } catch {
                    if !Task.isCancelled { problem = Problem(error) ?? Problem(title: String(localized: "This code expired"), message: String(localized: "Codes work for ten minutes.")) }
                }
            }
            // Cancel or a swipe. After an approval the comparison takes over and nothing may be undone here.
            .onDisappear { if !isFinished { model.cancelJoin() } }
        }
    }
}

/// The fingerprint both devices must show. This is what catches a server that swapped the keys.
struct CompareWordsScreen: View {
    let words: String
    @Environment(AppModel.self) private var model
    @State private var asksMismatch = false

    var body: some View {
        NavigationStack {
            ActionPage {
                VStack(alignment: .leading, spacing: 24) {
                    Text("Look at your other device. It must show exactly these words, in this order.").font(.title3)
                    FingerprintWords(words: words)
                    Text("If they differ, someone may be standing between your devices.").foregroundStyle(.secondary)
                }
                .padding(24).readableWidth()
            } actions: {
                    AsyncButton { try await model.wordsMatch() } label: { Text("They match").frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent)
                    Button(role: .destructive) { asksMismatch = true } label: { Text("They don’t match").frame(maxWidth: .infinity) }.buttonStyle(.bordered)
            }
            .navigationTitle("Compare the words")
            .inlineTitle()
            .alert("The connection may have been tampered with", isPresented: $asksMismatch) {
                Button("Stop", role: .destructive) { model.run(withoutCore: { try await model.wordsDiffer() }) }
                Button("Compare again", role: .cancel) {}
            } message: {
                Text("This device is not added, and what is on it stays as it was. On your other device, remove this device under Devices and agents. Then try again on a network you trust.")
            }
        }
    }
}

struct FingerprintWords: View {
    let words: String
    private var list: [String] { words.split(whereSeparator: { $0.isWhitespace || $0 == "-" }).map(String.init) }

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), spacing: 12)], spacing: 12) {
            ForEach(Array(list.enumerated()), id: \.offset) { index, word in
                Text(verbatim: "\(index + 1). \(word)").font(.title3.weight(.semibold)).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 10))
            }
        }
        .accessibilityElement(children: .combine)
    }
}
