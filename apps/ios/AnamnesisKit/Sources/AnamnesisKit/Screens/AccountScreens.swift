import AnamnesisCore
import SwiftUI

// For everyone, also someone who is frightened or in a hurry: one action on each page, and plain words.

/// One step: a heading, a little text, and the buttons at the bottom.
struct StepPage<Content: View, Actions: View>: View {
    let title: LocalizedStringKey
    let symbol: String
    var tint: Color = .accentColor
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        ActionPage(alwaysVisible: true) {
            VStack(alignment: .leading, spacing: 20) {
                Image(systemName: symbol).font(.system(size: 44)).foregroundStyle(tint).accessibilityHidden(true)
                Text(title).font(.title.bold()).accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 12, content: content).font(.title3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(24).readableWidth()
        } actions: { actions() }
        .inlineTitle()
    }
}

struct Wide: View {
    let title: LocalizedStringKey
    init(_ title: LocalizedStringKey) { self.title = title }
    var body: some View { Text(title).frame(maxWidth: .infinity) }
}

// MARK: Settings, Account

struct AccountScreen: View {
    var body: some View {
        List {
            Section { item(.addPasskey, "Add a passkey", "A spare key to your records", "person.badge.key") }
            Section { item(.signOutElsewhere, "Sign out everywhere else", "For a lost or stolen phone", "exclamationmark.shield") }
            Section { item(.signOut, "Sign out", "Only here", "rectangle.portrait.and.arrow.right") }
            Section { item(.deleteAccount, "Delete account", "You have 7 days to change your mind", "trash") }
        }
        .insetGroups()
        .navigationTitle("Account")
        .inlineTitle()
    }

    private func item(_ route: Route, _ title: LocalizedStringKey, _ text: LocalizedStringKey, _ symbol: String) -> some View {
        NavigationLink(value: route) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.headline)
                    Text(text).font(.subheadline).foregroundStyle(.secondary)
                }
            } icon: { Image(systemName: symbol) }
            .padding(.vertical, 8)
        }
    }
}

struct AddPasskeyScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var step = Step.start
    enum Step { case start, confirm, done }

    var body: some View {
        switch step {
        case .start:
            StepPage(title: "Add a passkey", symbol: "person.badge.key") {
                Text("A second passkey is a spare key. Save it in another place than the first one, for example in a password manager.")
                Text("Do you have another kind of phone too? Sign in there. It will offer you a passkey of its own.")
            } actions: {
                AsyncButton { step = try await model.addPasskey() ? .done : .confirm } label: { Wide("Add a passkey") }.buttonStyle(.main)
            }
        case .confirm:
            ConfirmPasskeyScreen { try await model.confirmPasskey(); step = .done }
        case .done:
            StepPage(title: "Your new passkey is ready", symbol: "checkmark.circle", tint: .green) {
                Text("You can now sign in with it too.")
            } actions: {
                Button { dismiss() } label: { Wide("Done") }.buttonStyle(.main)
            }
            .navigationBarBackButtonHidden()
        }
    }
}

struct SignOutElsewhereScreen: View {
    enum Reason { case lostPhone, needsRepair, serverRestored }
    var reason = Reason.lostPhone
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var step = Step.start
    @State private var problem: Problem?
    enum Step { case start, working, losing([UnreadableRecord]), leftovers([UnreadableRecord]), older([OlderFiles]), done(hasLate: Bool) }
    /// This phone cannot get in, or not go on, otherwise.
    private var isEntering: Bool { reason != .lostPhone }

    var body: some View {
        page.problemAlert($problem)
            .onDisappear { if !isWorking { Task { await model.letOthersGoOn() } } }
    }

    private var isWorking: Bool { if case .working = step { true } else { false } }

    private func work(from page: Step, agreed: [UnreadableRecord] = [], _ work: @escaping @MainActor () async throws -> [UnreadableRecord]?) {
        step = .working
        Task {
            do {
                if let lost = try await work() { step = .losing(lost); return }
                let left = agreed.isEmpty ? [] : await model.unreadable()
                if left.isEmpty { await offerOlder() } else { step = .leftovers(left) }
            } catch {
                step = page
                problem = Problem(error)
            }
        }
    }

    private func offerOlder() async {
        let files = await model.olderFiles()
        if files.isEmpty { await finish() } else { step = .older(files) }
    }

    private func finish() async { step = .done(hasLate: await model.hasLateEntries()) }

    private func start() { work(from: .start) { try await model.signOutElsewhere() } }

    private var title: LocalizedStringKey {
        switch reason {
        case .lostPhone: "Sign out everywhere else"
        case .needsRepair: "This phone cannot get in yet"
        case .serverRestored: "Our server was restored from a backup"
        }
    }

    @ViewBuilder private var page: some View {
        switch step {
        case .start:
            StepPage(title: title, symbol: "exclamationmark.shield", tint: .orange) {
                switch reason {
                case .lostPhone: Text("Do this when a phone is lost or stolen.")
                case .needsRepair:
                    Text("Your account has too many phones, or needs a repair.")
                    Text("Do you have another phone with Anamnesis? Open the app there once. Then tap Try again here. That may be enough.")
                case .serverRestored: Text("Our server went back to an older copy. Everyone you signed out before may have access again. Sign out everywhere else to end that.")
                }
                Text("Everyone else loses access: your other phones, your other passkeys and all AI agents.")
                Text(reason == .serverRestored ? "Nothing on this phone is lost." : "Your records stay.")
                Text("On your other phones, sign in again with your passkey. Connect your AI agents again.")
                Text("This can take a few minutes.")
            } actions: {
                // The way in which nothing is lost comes first.
                if reason == .needsRepair {
                    AsyncButton { try await model.signIn() } label: { Wide("Try again") }.buttonStyle(.main)
                    Button { start() } label: { Wide("Sign out everywhere else") }.buttonStyle(.bordered)
                } else {
                    Button { start() } label: { Wide("Sign out everywhere else") }.buttonStyle(.main)
                }
                if isEntering { AsyncButton { await model.enter() } label: { Wide("Not now") }.buttonStyle(.bordered) }
            }
        case .working:
            StepPage(title: "Signing out everywhere else…", symbol: "hourglass") {
                ProgressView().controlSize(.large).padding(.vertical, 12)
                Text("This can take several minutes.")
                Text("Please keep Anamnesis open until it is done.").bold()
            } actions: {}
            .navigationBarBackButtonHidden()
            .interactiveDismissDisabled()
            .keepsScreenOn()
        case .losing(let lost):
            // No version of the record is lost: only a picture or a file of it.
            let files = lost.filter { $0.versions == 0 }.count
            StepPage(title: files == lost.count ? "Some files will be lost" : "Some records will be lost", symbol: "exclamationmark.triangle", tint: .orange) {
                if files < lost.count { Text("This phone cannot read some of your records. If you go on, nobody can ever read them again.") }
                if files > 0 { Text("This phone cannot open some of your pictures or files. If you go on, nobody can ever open them again.") }
                Text("Do you have another phone that works? Open Anamnesis there first, and do this there.")
            } actions: {
                Button { step = .start; Task { await model.letOthersGoOn() } } label: { Wide("Go back") }.buttonStyle(.main)
                Button(role: .destructive) { work(from: .start, agreed: lost) { try await model.finishSignOutElsewhere(agreed: lost) } } label: { Wide("Go on and lose them") }.buttonStyle(.bordered)
            }
            .navigationBarBackButtonHidden()
        case .leftovers(let left):
            StepPage(title: "Delete what nobody can read?", symbol: "trash") {
                Text("Nobody can read some of your records any more.")
                Text("Another phone of yours may still have them. If you delete them, they are gone there too.")
            } actions: {
                AsyncButton { await offerOlder() } label: { Wide("Keep them") }.buttonStyle(.main)
                AsyncButton(role: .destructive) { try await model.deleteUnreadable(left); await offerOlder() } label: { Wide("Delete them") }.buttonStyle(.bordered)
            }
            .navigationBarBackButtonHidden()
        case .older(let files):
            StepPage(title: "Delete old files?", symbol: "trash") {
                Text("Older versions of these documents have files that you no longer see.")
                ForEach(files, id: \.document) { file in
                    Text("\(file.title ?? String(localized: "A document")): \(Int(file.files)) files, \(Int64(clamping: file.bytes).formatted(.byteCount(style: .file)))").bold()
                }
                Text("The documents themselves stay.")
            } actions: {
                AsyncButton { await finish() } label: { Wide("Keep them") }.buttonStyle(.main)
                AsyncButton(role: .destructive) { try await model.deleteOlderFiles(files); await finish() } label: { Wide("Delete them") }.buttonStyle(.bordered)
            }
            .navigationBarBackButtonHidden()
        case .done(let hasLate):
            StepPage(title: "You are signed out everywhere else", symbol: "checkmark.circle", tint: .green) {
                Text("Only this phone and the passkey you just used can open your records.")
                if hasLate { Text("Something was added while our server was out of date. Please look at it.").bold() }
                Text("Does someone know the passcode of your lost phone? Then change the password of your Apple or Google account too.")
            } actions: {
                if hasLate { NavigationLink(value: Route.late) { Wide("Look at it") }.buttonStyle(.main) }
                let done = AsyncButton { if isEntering { await model.enter() } else { dismiss() } } label: { Wide("Done") }
                if hasLate { done.buttonStyle(.bordered) } else { done.buttonStyle(.main) }
                if !isEntering { NavigationLink(value: Route.addPasskey) { Wide("Add a passkey") }.buttonStyle(.bordered) }
            }
            .navigationBarBackButtonHidden()
        }
    }
}

struct SignOutScreen: View {
    @Environment(AppModel.self) private var model
    @State private var problem: Problem?
    @State private var isRunning = false

    var body: some View {
        StepPage(title: "Sign out", symbol: "rectangle.portrait.and.arrow.right") {
            Text("Your records are removed from this phone. They stay in your account.")
            Text("To see them again, sign in with your passkey.")
        } actions: {
            Button { leave(losing: false) } label: { Wide("Sign out").opacity(isRunning ? 0.3 : 1).overlay { if isRunning { ProgressView() } } }
                .buttonStyle(.main).disabled(isRunning)
        }
        .alert("You are still signed in", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } }), presenting: problem) { _ in
            Button("Stay signed in", role: .cancel) {}
            Button(model.sync.waiting > 0 ? "Sign out and lose the changes" : "Sign out anyway", role: .destructive) { leave(losing: true) }
        } message: { problem in
            if model.sync.waiting > 0 { Text("Some changes are only on this phone. Connect to the internet and try again, so they are not lost.") }
            else { Text(problem.message) }
        }
    }

    private func leave(losing: Bool) {
        isRunning = true
        Task {
            do { try await model.signOut(loseUnsent: losing) } catch { problem = Problem(error) }
            isRunning = false
        }
    }
}

struct DeleteAccountScreen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        StepPage(title: "Delete account", symbol: "trash", tint: .red) {
            Text("All your records will be deleted on \(Day.adding(7, to: .now).formatted(date: .long, time: .omitted)).")
            Text("Until then, you can sign in and keep your account. After that, nobody can bring your records back.")
        } actions: {
            AsyncButton(role: .destructive) { try await model.deleteAccount() } label: { Wide("Delete account") }.buttonStyle(.borderedProminent).tint(.red)
        }
    }
}

// MARK: When something happened to the account

/// Shown on Today, above everything else.
struct StandingNotice: View {
    let standing: AppModel.Standing

    var body: some View {
        NavigationLink(value: Route.standing) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(StandingScreen.title(standing)).font(.headline)
                    Text("See what to do").font(.subheadline).foregroundStyle(.secondary)
                }
            } icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
        }
    }
}

/// Says what happened and offers the way out. It never erases anything by itself.
struct StandingScreen: View {
    /// Fills the screen when the app opens. From the Today screen it is a page to go back from.
    var isWhole = false
    @Environment(AppModel.self) private var model

    static func title(_ standing: AppModel.Standing) -> LocalizedStringKey {
        switch standing {
        case .normal: ""
        case .accessEnded: "Please sign in again"
        case .closing(let date?): "Your account will be deleted on \(date.formatted(date: .long, time: .omitted))"
        case .closing(nil): "Your account will be deleted soon"
        case .logChanged: "Something is wrong with your account"
        }
    }

    var body: some View {
        StepPage(title: Self.title(model.standing), symbol: symbol, tint: .orange) {
            Text(explanation)
            if model.hasRecords, model.standing != .normal { Text("Your records are still on this phone.") }
        } actions: {
            switch model.standing {
            case .normal: EmptyView()
            case .accessEnded, .logChanged:
                AsyncButton { try await model.signIn() } label: { Wide("Sign in") }.buttonStyle(.main)
            case .closing:
                AsyncButton { try await model.keepAccount() } label: { Wide("Keep my account") }.buttonStyle(.main)
            }
            if isWhole {
                if model.hasRecords { Button { model.lookAtRecords() } label: { Wide("Look at my records") }.buttonStyle(.bordered) }
                else { AsyncButton { try await model.signOut(loseUnsent: true) } label: { Wide("Sign out") }.buttonStyle(.bordered) }
            }
        }
    }

    private var symbol: String {
        if case .closing = model.standing { "trash" } else { "person.badge.key" }
    }

    private var explanation: LocalizedStringKey {
        switch model.standing {
        case .normal: ""
        case .accessEnded: "You were signed out from another phone. Changes you made here are kept."
        case .closing: "Do you want to keep it? You can still do that now."
        case .logChanged: "Some of your records look different on our server than before. Nothing new is loaded until you sign in again."
        }
    }
}
