import AnamnesisCore
import SwiftUI

/// Loads from the core, shows the result, and loads again after every change.
struct Loaded<Value: Sendable, Content: View>: View {
    @Environment(AppModel.self) private var model
    private let key: String
    private let load: @Sendable (any HealthCore) async throws -> Value
    private let content: (Value) -> Content
    @State private var value: Value?
    @State private var problem: Problem?
    @State private var attempt = 0

    /// `key` names anything besides the records that the result depends on.
    init(_ key: String = "", load: @escaping @Sendable (any HealthCore) async throws -> Value, @ViewBuilder content: @escaping (Value) -> Content) {
        self.key = key
        self.load = load
        self.content = content
    }

    private struct Trigger: Equatable {
        var key: String
        var revision: Int
        var attempt: Int
    }

    var body: some View {
        Group {
            if let problem {
                ContentUnavailableView {
                    Label(problem.title, systemImage: "exclamationmark.triangle")
                } description: {
                    Text(problem.message)
                } actions: {
                    Button("Try again") { attempt += 1 }
                }
            } else if let value {
                content(value)
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: Trigger(key: key, revision: model.revision, attempt: attempt)) {
            do {
                let result = try await load(model.core)
                guard !Task.isCancelled else { return }
                value = result
                problem = nil
            } catch {
                guard !Task.isCancelled else { return }
                problem = Problem(error)
            }
        }
    }
}

/// A button for work that can fail. It shows progress, blocks a second tap and explains a failure in place.
struct AsyncButton<Label: View>: View {
    var role: ButtonRole?
    let action: @MainActor () async throws -> Void
    @ViewBuilder let label: () -> Label
    @State private var isRunning = false
    @State private var problem: Problem?

    init(role: ButtonRole? = nil, action: @escaping @MainActor () async throws -> Void, @ViewBuilder label: @escaping () -> Label) {
        self.role = role
        self.action = action
        self.label = label
    }

    var body: some View {
        Button(role: role) {
            isRunning = true
            Task {
                do { try await action() } catch { problem = Problem(error) }
                isRunning = false
            }
        } label: {
            label().opacity(isRunning ? 0.3 : 1).overlay { if isRunning { ProgressView() } }
        }
        .disabled(isRunning)
        .problemAlert($problem)
    }
}

extension AsyncButton where Label == Text {
    init(_ title: LocalizedStringKey, role: ButtonRole? = nil, action: @escaping @MainActor () async throws -> Void) {
        self.init(role: role, action: action) { Text(title) }
    }
}

/// Side by side, or below each other when the text is very large. `ViewThatFits` measures wrongly inside a list row.
struct Beside<Content: View>: View {
    @Environment(\.dynamicTypeSize) private var size
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        if size.isAccessibilitySize { VStack(alignment: .leading, spacing: 12, content: content) }
        else { HStack(alignment: .top, spacing: spacing, content: content) }
    }
}

extension View {
    func problemAlert(_ problem: Binding<Problem?>) -> some View {
        alert(
            problem.wrappedValue?.title ?? "",
            isPresented: Binding(get: { problem.wrappedValue != nil }, set: { if !$0 { problem.wrappedValue = nil } }),
            presenting: problem.wrappedValue
        ) { _ in
            Button("OK", role: .cancel) {}
        } message: { problem in
            Text(problem.message)
        }
    }

    /// Wide enough to tap, narrow enough to read on an iPad.
    func readableWidth() -> some View { frame(maxWidth: 560).frame(maxWidth: .infinity) }
}
