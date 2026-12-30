import AnamnesisCore
import SwiftUI

/// What others wrote after their access had ended, while the server was an older copy. Nothing of it counts until the user keeps it.
struct LateEntriesScreen: View {
    var body: some View {
        Loaded { try await $0.lateEntries() } content: { entries in
            List {
                if !entries.isEmpty {
                    Section {
                        Text("First sign in on your other phones. What you added there comes back by itself.").font(.title3)
                        Text("Then look at each entry here. Keep only what you know.").font(.title3)
                    }
                    .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
                ForEach(entries, id: \.entry.envelope.versionId) { late in
                    NavigationLink(value: Route.lateEntry(late.entry.envelope.versionId)) {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(verbatim: late.title).font(.headline)
                                Text(verbatim: late.who).font(.subheadline).foregroundStyle(.secondary)
                                if let when = late.when { Text(verbatim: when).font(.subheadline).foregroundStyle(.secondary) }
                            }
                        } icon: { Image(systemName: late.entry.kind.symbol) }
                            .padding(.vertical, 6).accessibilityElement(children: .combine)
                    }
                }
            }
            .insetGroups()
            .overlay { if entries.isEmpty { ContentUnavailableView("Nothing to check", systemImage: "checkmark.circle") } }
        }
        .navigationTitle("Added while the server was out of date")
        .inlineTitle()
    }
}

struct LateEntryScreen: View {
    let version: String
    @Environment(\.dismiss) private var dismiss
    @State private var asks = false
    @State private var problem: Problem?
    @Environment(AppModel.self) private var model
    private struct Content: Sendable { var late: LateEntry?; var linked: [String: Record] = [:] }

    var body: some View {
        let version = version
        Loaded(version) { core in
            guard let late = try await core.lateEntries().first(where: { $0.entry.envelope.versionId == version }) else { return Content() }
            return Content(late: late, linked: try await core.linked([late.entry.body] + (late.current.map { [$0.body] } ?? [])))
        } content: { data in
            if let late = data.late { page(late, data.linked) } else { ContentUnavailableView("Nothing to check", systemImage: "checkmark.circle") }
        }
        .inlineTitle()
        .problemAlert($problem)
    }

    private func page(_ late: LateEntry, _ linked: [String: Record]) -> some View {
        List {
            Section("Added by") {
                Text(verbatim: late.who)
                if let when = late.when { Text(verbatim: when).foregroundStyle(.secondary) }
            }
            if case .document(let document) = late.entry.body, !document.files.isEmpty {
                Section { OriginalView(source: .late(versionId: version)).frame(height: 320).listRowInsets(EdgeInsets()) }
            }
            if late.isRemoval {
                Section("What was added") { Text("The record was marked as wrong. If you keep this entry, the record goes away.") }
            } else {
                Section("What was added") { RecordFields(late.entry.body, linked: linked) }
            }
            Section("In your records now") {
                if let current = late.current { RecordFields(current.body, linked: linked) } else { Text("Nothing").foregroundStyle(.secondary) }
            }
        }
        .insetGroups()
        .navigationTitle(late.title)
        .safeAreaInset(edge: .bottom) {
            VStack(spacing: 12) {
                AsyncButton { try await model.keepLate(version); dismiss() } label: { Wide("Keep") }.buttonStyle(.bordered)
                Button(role: .destructive) { asks = true } label: { Wide("Delete") }.buttonStyle(.bordered)
            }
            .controlSize(.large).padding(.horizontal, 24).padding(.vertical, 12).readableWidth().background(.bar)
        }
        .confirmationDialog("Delete this entry?", isPresented: $asks, titleVisibility: .visible) {
            Button("Delete", role: .destructive) {
                Task { do { try await model.discardLate(version); dismiss() } catch { problem = Problem(error) } }
            }
        } message: {
            Text(late.current == nil ? "It is deleted for good, on all your phones." : "What is in your records now stays.")
        }
    }
}

extension LateEntry {
    /// Never the entry's own source: whoever wrote it chose that, and "Myself" would be easy to say.
    var who: String { agentName ?? String(localized: "Another phone: one of yours, or a stolen one") }
    var title: String { isRemoval ? String(localized: "\(entry.title), marked as wrong") : entry.title }
    var when: String? { at.map { Date(timestamp: $0).formatted(date: .long, time: .shortened) } }
    var isRemoval: Bool { entry.envelope.state == .enteredInError }
}
