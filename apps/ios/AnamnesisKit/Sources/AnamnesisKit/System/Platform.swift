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

    static var deviceName: String {
        #if os(iOS)
        UIDevice.current.name // The model name, unless Apple granted the entitlement for the user's own name.
        #else
        "Mac"
        #endif
    }

    static func openSettings() {
        #if os(iOS)
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        #endif
    }

    static func announce(_ text: String) {
        AccessibilityNotification.Announcement(text).post()
    }
}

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

    @ViewBuilder func insetGroups() -> some View {
        #if os(iOS)
        listStyle(.insetGrouped)
        #else
        self
        #endif
    }
}
