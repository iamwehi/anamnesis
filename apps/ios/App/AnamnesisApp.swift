import AnamnesisKit
import AnamnesisShared
import BackgroundTasks
import SwiftUI
import UserNotifications

@main
struct AnamnesisApp: App {
    @UIApplicationDelegateAdaptor(PushDelegate.self) private var delegate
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
        var address: URL?
        #if DEBUG
        // `-server http://localhost:…` for tests against a server on this Mac.
        address = UserDefaults.standard.string(forKey: "server").flatMap(URL.init(string:))
        #endif
        #if DEMO
        let phone = Demo.phone()
        let settings = AppSettings(defaults: Demo.defaults())
        #else
        guard let phone = Phone.shared(server: address) else { fatalError("AnamnesisServerURL or AnamnesisAppGroup is missing from Info.plist") }
        let settings = AppSettings()
        #endif
        var passkeys: any PasskeyPerforming = SystemPasskeys()
        // The package has them in Debug builds only.
        #if DEBUG && !DEMO
        if let debug = DebugPasskeys.fromArguments(server: phone.server) { passkeys = debug }
        #endif
        let model = AppModel(phone: phone, settings: settings, passkeys: passkeys)
        PushDelegate.model = model
        _model = State(initialValue: model)
        _lock = State(initialValue: AppLock(isOn: { settings.appLock && AppLock.isAvailable }))
    }

    var body: some Scene {
        WindowGroup {
            #if DEMO
            RootView(model: model, lock: lock).task { await Demo.fill(model) }
            #else
            RootView(model: model, lock: lock)
            #endif
        }
        .backgroundTask(.appRefresh(Self.refresh)) {
            await Self.planRefresh()
            await model.refreshInBackground()
        }
        .onChange(of: phase) { _, phase in if phase == .background { Self.planRefresh() } }
    }
}

/// Tells our server where to send alerts, and shows them while the app is open.
final class PushDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    @MainActor static var model: AppModel?

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        application.registerForRemoteNotifications()
        return true
    }
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        #if DEBUG
        let platform = "apns-sandbox"
        #else
        let platform = "apns"
        #endif
        Self.model?.push = (platform, token.map { String(format: "%02x", $0) }.joined())
    }
    /// Without a push the local reminders still work.
    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {}
    /// A silent push is only a hint to sync.
    func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any]) async -> UIBackgroundFetchResult {
        await Self.model?.refreshInBackground()
        return .newData
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list, .sound] }
}
