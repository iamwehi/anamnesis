import SwiftUI

/// Covers the app in the app switcher and while it is locked.
struct ShieldView: View {
    let lock: AppLock

    var body: some View {
        ZStack {
            Rectangle().fill(.background).ignoresSafeArea()
            VStack(spacing: 24) {
                Image(systemName: "heart.text.clipboard").font(.system(size: 56)).foregroundStyle(.tint).accessibilityHidden(true)
                if lock.isLocked {
                    Text("Anamnesis is locked").font(.title2.bold())
                    Button("Unlock") { Task { await lock.unlock() } }
                        .buttonStyle(.main).controlSize(.large).disabled(lock.isAsking)
                }
            }
            .padding()
        }
        .accessibilityAddTraits(.isModal)
    }
}

#if os(iOS)
import UIKit

/// A window above everything. An overlay in the main window would leave open sheets readable.
@MainActor final class PrivacyShield {
    private var window: UIWindow?

    func update(isCovered: Bool, lock: AppLock) {
        // VoiceOver and a connected keyboard would still reach the windows below.
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for other in scene.windows where other !== window {
                other.accessibilityElementsHidden = isCovered
                if lock.isLocked { other.endEditing(true) }
            }
        }
        guard isCovered else {
            window?.isHidden = true
            window = nil
            return
        }
        guard window == nil else { return }
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard let scene = scenes.first(where: { $0.activationState != .unattached }) else { return }
        let window = UIWindow(windowScene: scene)
        window.windowLevel = .alert + 1
        window.rootViewController = UIHostingController(rootView: ShieldView(lock: lock))
        window.isHidden = false
        self.window = window
    }
}
#endif

struct PrivacyShielding: ViewModifier {
    let lock: AppLock
    @Environment(\.scenePhase) private var phase
    #if os(iOS)
    @State private var shield = PrivacyShield()
    #endif

    func body(content: Content) -> some View {
        content
            .onChange(of: phase, initial: true) { _, phase in
                switch phase {
                case .background: lock.wentToBackground()
                case .active:
                    lock.returned()
                    Task { await lock.askOnArrival() }
                default: break
                }
                cover()
            }
            .onChange(of: lock.isLocked) { cover() }
    }

    private func cover() {
        #if os(iOS)
        shield.update(isCovered: phase != .active || lock.isLocked, lock: lock)
        #endif
    }
}
