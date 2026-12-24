import AnamnesisCore
import SwiftUI

struct AgentsScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isApproving = false
    @State private var ending: Agent?
    private struct Content: Sendable { var agents: [Agent]; var fingerprint: String? }

    var body: some View {
        Loaded { Content(agents: try await $0.agents(), fingerprint: await $0.fingerprint()) } content: { data in
            List {
                Section { Button("Add an AI agent", systemImage: "plus") { isApproving = true } }
                let active = data.agents.filter { !$0.ended }, ended = data.agents.filter(\.ended)
                Section("AI agents") {
                    if active.isEmpty { Text("No agent can read your record.").foregroundStyle(.secondary) }
                    ForEach(active, id: \.id) { agent in
                        VStack(alignment: .leading, spacing: 12) {
                            AgentRow(agent: agent)
                            Button("End access", role: .destructive) { ending = agent }.buttonStyle(.bordered)
                        }
                    }
                }
                if !ended.isEmpty { Section("No longer has access") { ForEach(ended, id: \.id) { AgentRow(agent: $0) } } }
                if let fingerprint = data.fingerprint {
                    Section {
                        FingerprintWords(words: fingerprint)
                    } header: {
                        Text("Words of your account")
                    } footer: {
                        Text("A new agent asks you for these words.")
                    }
                }
            }
            .insetGroups()
        }
        .navigationTitle("AI agents")
        .inlineTitle()
        .sheet(isPresented: $isApproving) { ApproveSheet() }
        .confirmationDialog(ending.map { String(localized: "End the access of \($0.name)?") } ?? "", isPresented: Binding(get: { ending != nil }, set: { if !$0 { ending = nil } }), titleVisibility: .visible, presenting: ending) { agent in
            Button("End access", role: .destructive) { model.run { try await $0.endAgentAccess(agent: agent.id) } }
        } message: { _ in
            Text("It can read nothing new. What it has already read cannot be taken back.")
        }
    }
}

private struct AgentRow: View {
    let agent: Agent

    private var lines: [String] {
        var lines = [String(localized: "Added \(Date(timestamp: agent.issuedAt).formatted(date: .abbreviated, time: .omitted))")]
        for grant in agent.grants where !agent.ended {
            lines.append(grant.canPropose ? String(localized: "\(grant.collection.name): read and suggest") : String(localized: "\(grant.collection.name): read only"))
        }
        if let end = agent.expiresAt {
            let date = Date(timestamp: end)
            // An agent that was removed early has no date of its own here, so none is claimed.
            if !agent.ended { lines.append(String(localized: "Access ends \(date.formatted(date: .abbreviated, time: .omitted))")) }
            else if date < .now { lines.append(String(localized: "Access ended \(date.formatted(date: .abbreviated, time: .omitted))")) }
        }
        return lines
    }

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(agent.name).font(.headline)
                ForEach(lines, id: \.self) { Text($0).font(.subheadline).foregroundStyle(.secondary) }
            }
        } icon: {
            Image(systemName: "terminal")
        }
        .accessibilityElement(children: .combine)
    }
}

struct FingerprintWords: View {
    let words: String
    @ScaledMetric private var width = 130
    private var list: [String] { words.split(whereSeparator: { $0.isWhitespace || $0 == "-" }).map(String.init) }

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: width), spacing: 12)], spacing: 12) {
            ForEach(Array(list.enumerated()), id: \.offset) { index, word in
                Text(verbatim: "\(index + 1). \(word)").font(.title3.weight(.semibold)).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 10))
            }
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
                            .accessibilityLabel("Camera. Point it at the code of the agent.")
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
                    Text("The agent shows it. Never approve a code that somebody sent you.")
                }
            }
            .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
            .overlay { if isLooking { ProgressView().controlSize(.large) } }
            .navigationTitle("Add an AI agent")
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
                LabeledContent("Code") { Text(verbatim: preview.code).monospaced() }
            } footer: {
                Text("The code must be the same on the other screen.")
            }
            agent
            Section {
                AsyncButton {
                    try await model.core.approvePairing(pairing: preview.pairing, grants: consent.grants, expiresAt: consent.expiry(from: .now))
                    guard let words = try await model.core.fingerprint() else { return onDone() }
                    fingerprint = words
                } label: { Text("Approve").frame(maxWidth: .infinity) }
                .buttonStyle(.main)
                .disabled(consent.grants.isEmpty)
                AsyncButton(role: .destructive) { try await model.core.declinePairing(pairing: preview.pairing); onDone() } label: { Text("Decline").frame(maxWidth: .infinity) }
            }
        }
        .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
        .navigationTitle("Allow this agent?")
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
                Text("Give these six words to the agent.").font(.title3)
                FingerprintWords(words: words)
                Text("The agent needs them to check that it is connected to your account and to nobody else’s. If it says that they do not match, end its access under AI agents.").foregroundStyle(.secondary)
                Button(action: onDone) { Text("Done").frame(maxWidth: .infinity) }.buttonStyle(.main).controlSize(.large)
            }
            .padding(24).readableWidth()
        }
        .navigationTitle("Words for the agent")
        .inlineTitle()
        .navigationBarBackButtonHidden()
    }
}
