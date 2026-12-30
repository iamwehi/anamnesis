import AuthenticationServices
import SwiftUI
#if os(iOS)
import UIKit
typealias PlatformImage = UIImage
#else
import AppKit
typealias PlatformImage = NSImage
#endif

/// The few places where iPhone and Mac differ. The Mac build exists for tests only.
@MainActor enum Platform {
    static var keyWindow: ASPresentationAnchor {
        #if os(iOS)
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
        if let window = scene?.keyWindow { return window }
        return scene.map(UIWindow.init(windowScene:)) ?? UIWindow()
        #else
        return NSApp.keyWindow ?? NSWindow()
        #endif
    }

    /// iOS may stop the app as soon as it is put away. This asks for the time to finish. Call the result when done.
    static func finishing() -> @MainActor () -> Void {
        #if os(iOS)
        let task = Finishing()
        task.id = UIApplication.shared.beginBackgroundTask { MainActor.assumeIsolated { task.end() } }
        return { task.end() }
        #else
        return {}
        #endif
    }

    static func openSettings() {
        #if os(iOS)
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        #endif
    }

    static func openHealth() {
        #if os(iOS)
        if let url = URL(string: "x-apple-health://") { UIApplication.shared.open(url) }
        #endif
    }

    static func announce(_ text: String) {
        AccessibilityNotification.Announcement(text).post()
    }
}

#if os(iOS)
@MainActor private final class Finishing {
    var id = UIBackgroundTaskIdentifier.invalid
    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}
#endif

extension Image {
    init(platform image: PlatformImage) {
        #if os(iOS)
        self.init(uiImage: image)
        #else
        self.init(nsImage: image)
        #endif
    }
}

enum Keyboard { case decimal, signed, number, url }

extension View {
    @ViewBuilder func inlineTitle() -> some View {
        #if os(iOS)
        navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }

    @ViewBuilder func keyboard(_ kind: Keyboard) -> some View {
        #if os(iOS)
        switch kind {
        case .decimal: keyboardType(.decimalPad)
        case .signed: keyboardType(.numbersAndPunctuation)
        case .number: keyboardType(.numberPad)
        case .url: keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
        }
        #else
        self
        #endif
    }

    /// For codes and recovery words: no suggestions, no learning, no capitals.
    @ViewBuilder func plainTyping() -> some View {
        #if os(iOS)
        textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.asciiCapable)
        #else
        autocorrectionDisabled()
        #endif
    }

    @ViewBuilder func fullScreen(isPresented: Binding<Bool>, @ViewBuilder content: @escaping () -> some View) -> some View {
        #if os(iOS)
        fullScreenCover(isPresented: isPresented, content: content)
        #else
        sheet(isPresented: isPresented, content: content)
        #endif
    }

    @ViewBuilder func fullScreen<Item: Identifiable>(item: Binding<Item?>, @ViewBuilder content: @escaping (Item) -> some View) -> some View {
        #if os(iOS)
        fullScreenCover(item: item, content: content)
        #else
        sheet(item: item, content: content)
        #endif
    }

    /// For work that stops when the phone locks itself.
    @ViewBuilder func keepsScreenOn() -> some View {
        #if os(iOS)
        onAppear { UIApplication.shared.isIdleTimerDisabled = true }.onDisappear { UIApplication.shared.isIdleTimerDisabled = false }
        #else
        self
        #endif
    }

    @ViewBuilder func insetGroups() -> some View {
        #if os(iOS)
        listStyle(.insetGrouped).labelStyle(RowLabels())
        #else
        self
        #endif
    }
}

/// At the largest texts an icon would break words into pieces. The word is enough.
struct RowLabels: LabelStyle {
    @Environment(\.dynamicTypeSize) private var size
    func makeBody(configuration: Configuration) -> some View {
        if size.isAccessibilitySize { configuration.title } else { Label(configuration) }
    }
}
