import AnamnesisCore
import SwiftUI

/// Six rows. Apple Health is left out where there is none.
struct SettingsScreen: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack {
            List {
                Section {
                    row(.account, "Account", "person.crop.circle")
                    row(.calendar, "Reminders and calendar", "calendar")
                    if model.health.store.isAvailable { row(.appleHealth, "Apple Health", "heart.text.square") }
                    row(.privateAI, "Private AI", "sparkles")
                    row(.appLock, "App lock", "lock")
                    row(.agents, "Connected AI agents", "terminal")
                }
                Section { FootnoteRow("Anamnesis keeps your records. It does not give medical advice. It has no advertising and does not track you.") }
            }
            .insetGroups()
            .navigationTitle("Settings")
            .inlineTitle()
            .routes()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }

    private func row(_ route: Route, _ title: LocalizedStringKey, _ symbol: String) -> some View {
        NavigationLink(value: route) { Label(title, systemImage: symbol).padding(.vertical, 8) }
    }
}

struct PrivateAIScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isAsking = false

    var body: some View {
        Form {
            Section { Toggle("Use the private AI", isOn: choice) } footer: { Text("It reads your scans and answers your questions. Without it, scans are kept as pictures.") }
            Section { AIPoints() }
        }
        .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
        .navigationTitle("Private AI")
        .inlineTitle()
        .sheet(isPresented: $isAsking) {
            NavigationStack { AIConsent { model.settings.aiChoice = true; isAsking = false } refuse: { isAsking = false } }
        }
    }

    /// Turning it on shows what is shared and asks.
    private var choice: Binding<Bool> {
        Binding(get: { model.settings.aiChoice == true }, set: { if $0 { isAsking = true } else { model.settings.aiChoice = false } })
    }
}

struct AppLockScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock

    var body: some View {
        Form {
            Section { Toggle("Lock with Face ID or passcode", isOn: faceLock).disabled(!AppLock.isAvailable) } footer: {
                Text(AppLock.isAvailable ? "Asks when you come back after 30 seconds." : "Set a passcode for your phone first. It also protects your records.")
            }
            Section { Toggle("Show names in the widget", isOn: widgetNames) } footer: { Text("Off: the widget shows only the time of your next appointment, not what it is.") }
        }
        .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
        .navigationTitle("App lock")
        .inlineTitle()
    }

    /// Turning the lock on or off needs the same check as opening it.
    private var faceLock: Binding<Bool> {
        Binding(get: { model.settings.faceLock }, set: { new in
            Task {
                guard await lock.confirm() else { return }
                model.settings.faceLock = new
                // The lock hides names in the widget again, whatever was chosen before.
                if new { model.settings.widgetNamesChoice = nil }
                model.planOutside()
            }
        })
    }

    private var widgetNames: Binding<Bool> {
        Binding(get: { model.settings.showsWidgetNames }, set: { model.settings.widgetNamesChoice = $0; model.planOutside() })
    }
}
