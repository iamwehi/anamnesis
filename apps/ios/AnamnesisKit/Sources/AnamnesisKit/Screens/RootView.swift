import AnamnesisCore
import SwiftUI

/// The whole app, for the app target and the demo.
public struct RootView: View {
    private let model: AppModel
    private let lock: AppLock
    @Environment(\.scenePhase) private var scenePhase

    public init(model: AppModel, lock: AppLock) {
        self.model = model
        self.lock = lock
    }

    public var body: some View {
        PhaseView()
            .environment(model)
            .environment(lock)
            .modifier(PrivacyShielding(lock: lock))
            .task { await model.start() }
            .onOpenURL { model.open($0) }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { Task { await model.becameActive() } }
            }
    }
}

struct PhaseView: View {
    @Environment(AppModel.self) private var model
    @State private var asksErase = false

    var body: some View {
        @Bindable var model = model
        Group {
            switch model.phase {
            case .starting: ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failed(let problem, let canErase):
                ContentUnavailableView {
                    Label(problem.title, systemImage: "exclamationmark.triangle")
                } description: { Text(problem.message) } actions: {
                    AsyncButton("Try again") { await model.start() }.buttonStyle(.borderedProminent)
                    if canErase { Button("Clear this device", role: .destructive) { asksErase = true }
                        .confirmationDialog("Clear the record on this device?", isPresented: $asksErase, titleVisibility: .visible) {
                            Button("Clear this device", role: .destructive) { model.run(withoutCore: { try await model.eraseLocal() }) }
                        } message: {
                            Text("Your account stays on the server. Changes that were not uploaded from this device are lost.")
                        } }
                }
            case .signedOut: WelcomeScreen()
            case .locked: LockedScreen()
            case .comparing(let words): CompareWordsScreen(words: words)
            case .saveWords(let account):
                RecoveryWordsScreen(words: account.recoveryWords, title: "Recovery words", intro: "Write these words on paper, in this order. They open your record if you lose this device.", doneLabel: "Done") {
                    await model.recoveryWordsSaved()
                } extra: {}
            case .stopped: NavigationStack { StandingScreen(hasRecords: false).routes() }
            case .replacing(let pending): ReplacingScreen(pending: pending)
            case .replaced(let reconnect): ReplacedScreen(reconnect: reconnect)
            case .moving(let pending): MovingScreen(pending: pending)
            case .moved(let result): MovedScreen(result: result)
            case .ready: MainTabs()
            }
        }
        .problemAlert($model.problem)
    }
}

struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        TabView(selection: $model.tab) {
            Tab("Today", systemImage: "sun.max", value: AppModel.Tab.today) { TodayScreen() }
            Tab("Medicines", systemImage: "pills", value: AppModel.Tab.medicines) { MedicinesScreen() }
            Tab("Symptoms", systemImage: "waveform.path.ecg", value: AppModel.Tab.symptoms) { SymptomsScreen() }
            Tab("Care", systemImage: "stethoscope", value: AppModel.Tab.care) { CareScreen() }
            Tab("Records", systemImage: "folder", value: AppModel.Tab.records) { RecordsScreen() }
        }
        .tabViewStyle(.sidebarAdaptable)
    }
}
