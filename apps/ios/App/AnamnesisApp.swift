import AnamnesisGlance
import AnamnesisKit
import BackgroundTasks
import SwiftUI

@main
struct AnamnesisApp: App {
    @State private var model: AppModel
    @State private var lock: AppLock

    @Environment(\.scenePhase) private var phase

    /// The same name is in Info.plist.
    private static let refresh = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers").flatMap { ($0 as? [String])?.first } ?? ""

    /// A wish: iOS decides when, and may never do it.
    @MainActor private static func planRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: refresh)
        request.earliestBeginDate = .now.addingTimeInterval(4 * 3600)
        try? BGTaskScheduler.shared.submit(request)
    }

    init() {
        #if DEMO
        // Invented data in memory. Nothing is sent or stored, and this code is not in other configurations.
        let settings = AppSettings(defaults: UserDefaults(suiteName: "demo") ?? .standard, server: URL(string: "https://demo.invalid")!)
        // The screen tour starts from other places with these arguments.
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains("-ask-consent") { settings.aiChoice = nil }
        let services = AppServices.demo(arguments: arguments)
        #else
        guard let text = Bundle.main.object(forInfoDictionaryKey: "AnamnesisServerURL") as? String, let server = URL(string: text) else {
            fatalError("AnamnesisServerURL is missing from Info.plist")
        }
        #if DEBUG
        // `-server http://localhost:…` for tests against a server on this Mac.
        let address = UserDefaults.standard.string(forKey: "server").flatMap(URL.init(string:)) ?? server
        #else
        let address = server
        #endif
        let settings = AppSettings(server: address)
        let services = AppServices.live(server: address)
        #endif
        let model = AppModel(settings: settings, services: services)
        _model = State(initialValue: model)
        GlanceDoors.handler = { model.open($0) }
        _lock = State(initialValue: AppLock(isOn: { settings.faceLock }))
    }

    var body: some Scene {
        WindowGroup {
            #if DEMO
            // For the screen tour: saves a picture of every widget and says when it is done.
            if let folder = ProcessInfo.processInfo.environment["WIDGET_PICTURES"] { WidgetPicturesView(folder: URL(filePath: folder)) } else { RootView(model: model, lock: lock).environment(\.samplePaper, DemoContent.paper) }
            #else
            RootView(model: model, lock: lock)
            #endif
        }
        .backgroundTask(.appRefresh(Self.refresh)) {
            await Self.planRefresh()
            await model.refreshInBackground(isUnlocked: UIApplication.shared.isProtectedDataAvailable)
        }
        .onChange(of: phase) { _, phase in if phase == .background { Self.planRefresh() } }
    }
}
