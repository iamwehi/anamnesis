import AnamnesisCore
import SwiftUI

struct DevicesScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isApproving = false
    @State private var revoking: Principal?
    @State private var showsStolenAdvice = false
    @State private var isStolen = false
    private struct Content: Sendable { var principals: [Principal]; var fingerprint: String?; var hasRemoved: Bool }

    var body: some View {
        Loaded { Content(principals: try await $0.principals(), fingerprint: await $0.fingerprint(), hasRemoved: !(try await $0.removedDevices()).isEmpty) } content: { data in
            List {
                Section { Button("Add a device or agent", systemImage: "qrcode.viewfinder") { isApproving = true } }
                group("Devices", data.principals.filter { !$0.isAgent })
                let agents = data.principals.filter { $0.isAgent && !$0.ended }
                if agents.isEmpty { Section("AI agents") { Text("No agent can read your record.").foregroundStyle(.secondary) } } else { group("AI agents", agents) }
                group("No longer has access", data.principals.filter { $0.isAgent && $0.ended })
                Section {
                    Button("A device was lost or stolen", systemImage: "exclamationmark.shield") { isStolen = true }
                    if data.hasRemoved { NavigationLink(value: Route.theftReview) { Label("Changes by removed devices", systemImage: "doc.text.magnifyingglass") } }
                }
                if let fingerprint = data.fingerprint {
                    Section {
                        FingerprintWords(words: fingerprint)
                    } header: {
                        Text("Words of your account")
                    } footer: {
                        Text("Every device in your account shows the same words. If one shows other words, remove it. A new agent asks you for them.")
                    }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Devices and agents")
        .inlineTitle()
        .sheet(isPresented: $isApproving) { ApproveSheet() }
        .confirmationDialog(revoking.map { String(localized: "Remove \($0.name)?") } ?? "", isPresented: Binding(get: { revoking != nil }, set: { if !$0 { revoking = nil } }), titleVisibility: .visible, presenting: revoking) { principal in
            Button("Remove", role: .destructive) {
                model.run { core in
                    try await core.revoke(principal: principal.id)
                    if !principal.isAgent { showsStolenAdvice = true }
                }
            }
        } message: { principal in
            if principal.isAgent { Text("It loses access and your keys are changed. What it has already read cannot be taken back.") }
            else { Text("It loses access and your keys are changed. Records already on it stay there until it is erased.") }
        }
        .alert("The device was removed", isPresented: $showsStolenAdvice) {
            Button("It was lost or stolen") { isStolen = true }
            Button("OK", role: .cancel) {}
        } message: {
            Text("If someone used it while it was unlocked, they could still get in. Then replace all keys.")
        }
        .sheet(isPresented: $isStolen) { StolenDeviceFlow() }
    }

    private func canRemove(_ principal: Principal) -> Bool { !principal.isThisDevice && !principal.ended }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ principals: [Principal]) -> some View {
        if !principals.isEmpty {
            Section(title) {
                ForEach(principals, id: \.id) { principal in
                    PrincipalRow(principal: principal)
                        .swipeActions { if canRemove(principal) { Button("Remove", role: .destructive) { revoking = principal } } }
                        .contextMenu { if canRemove(principal) { Button("Remove", systemImage: "trash", role: .destructive) { revoking = principal } } }
                        .accessibilityActions { if canRemove(principal) { Button("Remove") { revoking = principal } } }
                }
            }
        }
    }
}

private struct PrincipalRow: View {
    let principal: Principal

    private var lines: [String] {
        var lines = [String(localized: "Added \(Date(timestamp: principal.issuedAt).formatted(date: .abbreviated, time: .omitted))")]
        for grant in principal.grants where !principal.ended {
            lines.append(grant.canPropose ? String(localized: "\(grant.collection.name): read and suggest") : String(localized: "\(grant.collection.name): read only"))
        }
        if let end = principal.expiresAt {
            let date = Date(timestamp: end)
            // An agent that was removed early has no date of its own here, so none is claimed.
            if !principal.ended { lines.append(String(localized: "Access ends \(date.formatted(date: .abbreviated, time: .omitted))")) }
            else if date < .now { lines.append(String(localized: "Access ended \(date.formatted(date: .abbreviated, time: .omitted))")) }
        }
        return lines
    }

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(principal.name).font(.headline)
                if principal.isThisDevice { Text("This device").font(.subheadline).foregroundStyle(.tint) }
                ForEach(lines, id: \.self) { Text($0).font(.subheadline).foregroundStyle(.secondary) }
            }
        } icon: {
            Image(systemName: principal.symbol)
        }
        .accessibilityElement(children: .combine)
    }
}

/// What the user allows an agent. Everything starts at the least access.
struct AgentConsent: Equatable {
    var general = true
    var sensitive = false
    var wearableRaw = false
    var canPropose = false
    var days = 30

    var grants: [AgentGrant] {
        [(general, RecordCollection.general), (sensitive, .sensitive), (wearableRaw, .wearableRaw)]
            .filter(\.0).map { AgentGrant(collection: $0.1, canPropose: canPropose && $0.1 != .wearableRaw) }
    }
    func expiry(from now: Date) -> Int64 { now.addingTimeInterval(Double(days) * 86400).timestamp }
}

struct ApproveSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var code = ""
    @State private var preview: PairingPreview?
    @State private var cameraDenied = false
    @State private var isScanning = false
    @State private var isLooking = false
    @State private var problem: Problem?

    var body: some View {
        NavigationStack {
            Form {
                #if os(iOS)
                Section {
                    if isScanning {
                        QRScanner { text in isScanning = false; look(text) }.frame(height: 280).listRowInsets(EdgeInsets())
                            .accessibilityLabel("Camera. Point it at the code on the other device.")
                    } else if cameraDenied {
                        Button("Allow the camera in Settings") { Platform.openSettings() }
                    } else {
                        Button("Scan a code", systemImage: "qrcode.viewfinder") { Task { await scan() } }
                    }
                }
                #endif
                Section {
                    TextField("Code", text: $code).plainTyping().monospaced()
                    Button("Continue") { look(code) }.disabled(code.trimmingCharacters(in: .whitespaces).isEmpty || isLooking)
                } header: {
                    Text("Or type the code")
                } footer: {
                    Text("The other device or the agent shows it. Never approve a code that somebody sent you.")
                }
            }
            .formStyle(.grouped)
            .overlay { if isLooking { ProgressView().controlSize(.large) } }
            .navigationTitle("Add a device or agent")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .navigationDestination(item: $preview) { ApprovalScreen(preview: $0) { dismiss() } }
            .problemAlert($problem)
        }
    }

    private func look(_ text: String) {
        isLooking = true
        Task {
            do { preview = try await model.core.previewPairing(code: text.trimmingCharacters(in: .whitespacesAndNewlines)) } catch { problem = Problem(error) }
            isLooking = false
        }
    }

    #if os(iOS)
    private func scan() async {
        if await CameraAccess.request() { isScanning = true } else { cameraDenied = true }
    }
    #endif
}

struct ApprovalScreen: View {
    let preview: PairingPreview
    let onDone: () -> Void
    @Environment(AppModel.self) private var model
    @State private var consent = AgentConsent()
    @State private var fingerprint: String?

    var body: some View {
        if let fingerprint { compare(fingerprint) } else { form }
    }

    private var form: some View {
        Form {
            Section {
                LabeledContent("Name", value: preview.name)
                LabeledContent("Kind") { Text(preview.isAgent ? "AI agent" : "Device") }
                LabeledContent("Code") { Text(verbatim: preview.code).monospaced() }
            } footer: {
                Text("The code must be the same on the other screen.")
            }
            if preview.isAgent { agent } else {
                Section { Label("This device will be able to read and change your whole record, and to add other devices. Approve it only if it is yours.", systemImage: "exclamationmark.triangle") }
            }
            Section {
                AsyncButton {
                    try await model.core.approvePairing(pairing: preview.pairing, grants: preview.isAgent ? consent.grants : [], expiresAt: preview.isAgent ? consent.expiry(from: .now) : nil)
                    guard let words = try await model.core.fingerprint() else { return onDone() }
                    fingerprint = words
                } label: { Text("Approve").frame(maxWidth: .infinity) }
                .buttonStyle(.borderedProminent)
                .disabled(preview.isAgent && consent.grants.isEmpty)
                AsyncButton(role: .destructive) { try await model.core.declinePairing(pairing: preview.pairing); onDone() } label: { Text("Decline").frame(maxWidth: .infinity) }
            }
        }
        .formStyle(.grouped)
        .navigationTitle(preview.isAgent ? "Allow this agent?" : "Add this device?")
        .inlineTitle()
    }

    @ViewBuilder private var agent: some View {
        Section {
            Label("The company behind this agent’s AI will see everything the agent reads. That happens outside the private AI of this app, and it cannot be undone later.", systemImage: "exclamationmark.triangle")
        }
        Section {
            Toggle("General records", isOn: $consent.general)
            Toggle("Sensitive records", isOn: $consent.sensitive)
            Toggle("Raw wearable readings", isOn: $consent.wearableRaw)
        } header: {
            Text("It can read")
        }
        Section {
            Toggle("It can suggest changes", isOn: $consent.canPropose)
        } footer: {
            Text("Suggestions wait until you check them. An agent can never change your record by itself.")
        }
        Section {
            Picker("Access ends after", selection: $consent.days) {
                Text("1 day").tag(1)
                Text("1 week").tag(7)
                Text("30 days").tag(30)
                Text("90 days").tag(90)
                Text("1 year").tag(365)
            }
        }
    }

    private func compare(_ words: String) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                Text(preview.isAgent ? "Give these six words to the agent." : "Your other device now shows these words. Compare them before you confirm there.").font(.title3)
                FingerprintWords(words: words)
                Text(preview.isAgent
                    ? "The agent needs them to check that it is connected to your account and to nobody else’s. If it says that they do not match, remove it under Devices and agents."
                    : "If they differ, choose that they don’t match on the other side, and remove it here under Devices and agents.").foregroundStyle(.secondary)
                Button(action: onDone) { Text("Done").frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent).controlSize(.large)
            }
            .padding(24).readableWidth()
        }
        .navigationTitle(preview.isAgent ? "Words for the agent" : "Compare the words")
        .inlineTitle()
        .navigationBarBackButtonHidden()
    }
}

extension Principal {
    /// Only the name says what kind of device it is.
    var symbol: String {
        if isAgent { return "terminal" }
        if ["ipad", "tablet"].contains(where: name.localizedCaseInsensitiveContains) { return "ipad" }
        return name.localizedCaseInsensitiveContains("mac") ? "laptopcomputer" : "iphone"
    }
}
