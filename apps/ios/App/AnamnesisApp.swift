import AnamnesisGlance
import AnamnesisKit
import SwiftUI

@main
struct AnamnesisApp: App {
    @State private var model: AppModel
    @State private var lock: AppLock
    private let responder: ReminderResponder

    init() {
        #if DEMO
        // Invented data in memory. Nothing is sent or stored, and this code is not in other configurations.
        let settings = AppSettings(defaults: UserDefaults(suiteName: "demo") ?? .standard, defaultServer: URL(string: "https://demo.invalid")!)
        // The screen tour starts from an empty app with this argument.
        let isSignedOut = ProcessInfo.processInfo.arguments.contains("-signed-out")
        let services = AppServices.demo(isSignedOut ? DemoCore(session: .noAccount, content: .empty) : DemoCore(), usesSystem: true)
        #else
        guard let text = Bundle.main.object(forInfoDictionaryKey: "AnamnesisServerURL") as? String, let server = URL(string: text) else {
            fatalError("AnamnesisServerURL is missing from Info.plist")
        }
        let settings = AppSettings(defaultServer: server)
        let services = AppServices.live()
        #endif
        let model = AppModel(settings: settings, services: services)
        _model = State(initialValue: model)
        // Both work without a screen: the system can start the app in the background for a tap.
        responder = ReminderResponder(model: model)
        GlanceActions.handler = { await model.handle($0) }
        _lock = State(initialValue: AppLock(isOn: { settings.faceLock }))
    }

    var body: some Scene {
        WindowGroup {
            #if DEMO
            // For the screen tour: saves a picture of every widget and says when it is done.
            if let folder = ProcessInfo.processInfo.environment["WIDGET_PICTURES"] { WidgetPicturesView(folder: URL(filePath: folder)) } else { RootView(model: model, lock: lock) }
            #else
            RootView(model: model, lock: lock)
            #endif
        }
    }
}
