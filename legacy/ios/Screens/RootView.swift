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
            .onChange(of: scenePhase) { _, phase in
                if phase == .background { model.wentAway() }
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
                    AsyncButton("Try again") { await model.start() }.buttonStyle(.main)
                    if canErase { Button("Clear this phone", role: .destructive) { asksErase = true }
                        .confirmationDialog("Clear the records on this phone?", isPresented: $asksErase, titleVisibility: .visible) {
                            Button("Clear this phone", role: .destructive) { model.run(withoutCore: { try await model.eraseLocal() }) }
                        } message: {
                            Text("Your account stays on the server. Changes that were not sent from this phone are lost.")
                        } }
                }
            case .signedOut: WelcomeScreen()
            case .firstScan: NavigationStack { FirstScanScreen() }
            case .confirming: NavigationStack { ConfirmPasskeyScreen { try await model.confirmPasskey() } }
            case .offeringPasskey: NavigationStack { OfferPasskeyScreen() }
            case .othersMustSignOut: NavigationStack { SignOutElsewhereScreen(reason: .needsRepair) }
            case .serverRestored: NavigationStack { SignOutElsewhereScreen(reason: .serverRestored).routes() }
            case .stopped: NavigationStack { StandingScreen(isWhole: true) }
            case .ready: MainTabs()
            }
        }
        .problemAlert($model.problem)
        .background { Color.clear.problemAlert($model.notice) }
    }
}

struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        TabView(selection: $model.tab) {
            Tab("Home", systemImage: "house", value: AppModel.Tab.home) { HomeScreen() }
            Tab("Records", systemImage: "folder", value: AppModel.Tab.records) { RecordsScreen() }
        }
        .fullScreen(isPresented: $model.isScanning) { ScanSheet() }
        .sheet(isPresented: $model.isAsking) { ChatSheet() }
        .sheet(isPresented: $model.isAdding, onDismiss: model.closedAdding) { AddSheet() }
        .sheet(isPresented: $model.isFeeling) { FeelingSheet() }
    }
}
