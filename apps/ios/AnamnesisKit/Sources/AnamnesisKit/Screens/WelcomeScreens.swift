import AnamnesisCore
import AnamnesisGlance
import SwiftUI

/// Three ways in. All of them end with a key that only this phone has.
struct WelcomeScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        NavigationStack {
            ActionPage {
                VStack(spacing: 20) {
                    Image(systemName: "heart.text.clipboard").font(.system(size: 64)).foregroundStyle(.tint).accessibilityHidden(true)
                    Text("Health records for you and the people you care for").font(.title.bold()).multilineTextAlignment(.center)
                    Text("Everything is encrypted on this phone. We cannot read it, and we cannot bring it back if every key is lost.").multilineTextAlignment(.center)
                    Text("It keeps records. It does not give medical advice.").font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
                .padding(24).readableWidth()
            } actions: {
                NavigationLink { CreateScreen() } label: { Wide("Start a new record") }.buttonStyle(.borderedProminent).tint(Brand.fill).accessibilityIdentifier("create")
                AsyncButton { try await signIn() } label: { Wide("Sign in with a passkey") }.buttonStyle(.bordered)
                NavigationLink { PairScreen() } label: { Wide("Connect with another device") }.buttonStyle(.bordered)
                NavigationLink { RestoreScreen() } label: { Wide("Restore from a backup") }.buttonStyle(.bordered)
            }
        }
    }
    private func signIn() async throws {
        let request = try await model.atPlace { try $0.signInOptions() }
        let credential = try await model.passkeys.signIn(optionsJSON: request.options)
        _ = try await model.begin { try $0.signIn(request: request, credential: credential) }
    }
}

/// With the two files that were kept apart.
struct RestoreScreen: View {
    @Environment(AppModel.self) private var model
    @State private var backup: Data?
    @State private var recovery: Data?
    @State private var connected = true
    @State private var picks = false
    @State private var picksRecovery = false
    var body: some View {
        Form {
            Section {
                Button { (picksRecovery, picks) = (false, true) } label: { LabeledContent("Backup") { Text(backup == nil ? "Choose" : "Chosen") } }
                Button { (picksRecovery, picks) = (true, true) } label: { LabeledContent("Recovery file") { Text(recovery == nil ? "Choose" : "Chosen") } }
            } header: { Text("You need the backup, and the recovery file or a passkey that opens it.").textCase(nil) }
            Section { Toggle("It was connected to our server", isOn: $connected) } footer: { Text("Then this phone connects again and gets what was written since the backup.") }
            Section {
                AsyncButton { if let backup { try await model.restore(backup: backup, recovery: recovery, connected: connected) } } label: { Wide(recovery == nil ? "Restore with a passkey" : "Restore") }.buttonStyle(.main).disabled(backup == nil)
            }
            .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
        }
        .formStyle(.grouped)
        .navigationTitle("Restore")
        .inlineTitle()
        .fileImporter(isPresented: $picks, allowedContentTypes: [.data]) { result in
            do {
                let data = try FileImport.bytes(try result.get())
                if picksRecovery { recovery = data } else { backup = data }
            } catch { model.problem = Problem(error) }
        }
    }
}

struct CreateScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        ActionPage {
            VStack(alignment: .leading, spacing: 16) {
                Text("A passkey opens your records").font(.title2.bold())
                Text("Face ID or your passcode uses it. With the same passkey you can open the records on a new phone.")
                Label { Text("If you lose the passkey, all your devices and the recovery file, the records are gone. Nobody can reset this, and neither can we.") } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange) }
            }
            .padding(24).readableWidth().frame(maxWidth: .infinity, alignment: .leading)
        } actions: {
            AsyncButton { try await create() } label: { Wide("Create a passkey") }.buttonStyle(.main)
            AsyncButton { _ = try await model.begin { try $0.create() } } label: { Wide("Only on this phone for now") }.buttonStyle(.bordered).accessibilityIdentifier("create-local")
        }
        .navigationTitle("New record")
        .inlineTitle()
    }

    private func create() async throws {
        let request = try await model.atPlace { try $0.passkeyOptions() }
        let credential = try await model.passkeys.register(optionsJSON: request.options)
        if try await model.begin({ try $0.createWithPasskey(request: request, credential: credential, again: nil) }) { return }
        // Some password managers give the key only when signing in.
        let options = try await model.atPlace { try $0.askAgain(request: request, credential: credential) }
        let again = try await model.passkeys.signIn(optionsJSON: options)
        guard try await model.begin({ try $0.createWithPasskey(request: request, credential: credential, again: again) }) else { throw Problem.unsuitablePasskey }
    }
}
extension Problem {
    static var unsuitablePasskey: Problem { Problem(title: String(localized: "This passkey cannot open encrypted data"), message: String(localized: "This password manager cannot do it. Choose another one, for example Apple’s Passwords app.")) }
}

/// Shows a code that a device of the account scans.
struct PairScreen: View {
    @Environment(AppModel.self) private var model
    @State private var device: NewDevice?
    @State private var problem: Problem?
    @State private var attempt = 0

    var body: some View {
        ActionPage {
            VStack(spacing: 18) {
                Text("On your other device, open Settings, Devices, and choose “Add a device”. Then scan this code.").multilineTextAlignment(.center)
                if let device { CodeView(code: device.code()) } else if problem == nil { ProgressView().frame(height: 260) }
                if let problem { Text(verbatim: problem.message).foregroundStyle(.red).multilineTextAlignment(.center) }
                Text("The code works once, for five minutes. Whoever scans it with their own device gets this phone into their account, so show it to nobody else.").font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            .padding(24).readableWidth()
        } actions: {
            if problem != nil { Button { problem = nil; device = nil; attempt += 1 } label: { Wide("New code") }.buttonStyle(.main) }
        }
        .navigationTitle("Connect")
        .inlineTitle()
        .keepsScreenOn()
        .task(id: attempt) { await wait() }
    }

    private func wait() async {
        do {
            let new = try await model.atPlace { try $0.startPairing() }
            device = new
            let end = Date.now.addingTimeInterval(5 * 60)
            while !Task.isCancelled, Date.now < end {
                try await Task.sleep(for: .seconds(2))
                do { if try await model.begin({ try $0.finishPairing(device: new) }) { return } } catch Failure.Offline { continue }
            }
            if !Task.isCancelled { problem = Problem(title: "", message: String(localized: "The code has expired.")) }
        } catch { if !Task.isCancelled { problem = Problem(error) } }
    }
}

/// A QR code, and the same as text.
struct CodeView: View {
    let code: String
    var body: some View {
        VStack(spacing: 12) {
            if let image = QRCode.image(code) {
                Image(decorative: image, scale: 1).interpolation(.none).resizable().scaledToFit().frame(maxWidth: 260).padding(12).background(.white, in: .rect(cornerRadius: 12)).accessibilityElement().accessibilityLabel("Code to scan")
            }
            DisclosureGroup("Show it as text") { Text(verbatim: code).font(.footnote.monospaced()).textSelection(.enabled) }
        }
    }
}

/// Scans a code, or takes it as text.
struct CodeEntry: View {
    let title: LocalizedStringKey
    let explanation: LocalizedStringKey
    let action: LocalizedStringKey
    let use: @MainActor (String) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    @State private var scans = false
    var body: some View {
        NavigationStack {
            Form {
                Section { Text(explanation) }
                Section {
                    #if os(iOS)
                    Button("Scan the code", systemImage: "qrcode.viewfinder") { Task { scans = await CameraAccess.request() } }
                    #endif
                    TextField("Or type it", text: $text, axis: .vertical).plainTyping().font(.footnote.monospaced()).accessibilityIdentifier("code")
                }
                Section { AsyncButton { try await use(text.trimmingCharacters(in: .whitespacesAndNewlines)); dismiss() } label: { Wide(action) }.buttonStyle(.main).disabled(text.isEmpty) }
                    .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
            }
            .formStyle(.grouped)
            .navigationTitle(title)
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            #if os(iOS)
            .fullScreen(isPresented: $scans) {
                NavigationStack { QRScanner { text = $0; scans = false }.ignoresSafeArea().toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { scans = false } } } }
            }
            #endif
        }
    }
}
