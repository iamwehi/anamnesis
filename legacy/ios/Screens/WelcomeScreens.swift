import AnamnesisCore
import AnamnesisGlance
import SwiftUI

/// Three short pages about what the app does. Both buttons are on each of them, so nobody has to read them.
struct WelcomeScreen: View {
    @Environment(AppModel.self) private var model
    @State private var page = 0
    @State private var isSigningUp = false

    init() {
        #if os(iOS)
        // The dots are white by default, also on white.
        UIPageControl.appearance().currentPageIndicatorTintColor = .tintColor
        UIPageControl.appearance().pageIndicatorTintColor = .systemGray3
        #endif
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                TabView(selection: $page) {
                    WelcomePage(title: "Scan your papers", text: "Take a photo of a prescription, result or letter. We put it in order.") { PaperPicture() }.tag(0)
                    WelcomePage(title: "Ask about your health", text: "You get an answer from your own records.") { ChatPicture() }.tag(1)
                    WelcomePage(title: "Only you can read it", text: "Your records are locked with your face or fingerprint. Not even we can open them.") { LockPicture() }.tag(2)
                }
                .pages()
                VStack(spacing: 12) {
                    Button { isSigningUp = true } label: { Wide("Create an account") }.buttonStyle(.main)
                    AsyncButton { try await model.signIn() } label: { Wide("Sign in") }.buttonStyle(.bordered)
                }
                .controlSize(.large).dynamicTypeSize(...DynamicTypeSize.accessibility2)
                .padding(.horizontal, 24).padding(.vertical, 12).readableWidth()
            }
            .navigationDestination(isPresented: $isSigningUp) { PasskeyScreen() }
        }
    }
}

private struct WelcomePage<Picture: View>: View {
    let title: LocalizedStringKey
    let text: LocalizedStringKey
    @ViewBuilder let picture: () -> Picture
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        // The dots are below the text, not on it.
        GeometryReader { space in
            ScrollView {
                VStack(spacing: 24) {
                    // At the largest text the words need the room of the picture.
                    if size < .accessibility3 {
                        picture().dynamicTypeSize(...DynamicTypeSize.xLarge).frame(maxWidth: 340)
                            .frame(height: size.isAccessibilitySize ? 170 : 270).scaleEffect(size.isAccessibilitySize ? 0.62 : 1)
                    }
                    VStack(spacing: 10) {
                        Text(title).font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
                        Text(text).font(.title3).foregroundStyle(.secondary)
                    }
                    .multilineTextAlignment(.center)
                }
                .padding(.horizontal, 24).padding(.vertical, 16).readableWidth()
                .frame(minHeight: space.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .padding(.bottom, 44)
    }
}

private struct PaperPicture: View {
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 28).fill(.tint.opacity(0.12))
            VStack(alignment: .leading, spacing: 11) {
                Image(systemName: "cross.case.fill").font(.title).foregroundStyle(.tint)
                ForEach([110.0, 130, 86, 120, 64], id: \.self) { width in Capsule().fill(.gray.opacity(0.35)).frame(width: width, height: 9) }
            }
            .padding(20).background(.white, in: .rect(cornerRadius: 10)).shadow(color: .black.opacity(0.18), radius: 8, y: 4).rotationEffect(.degrees(-4))
            Image(systemName: "viewfinder").font(.system(size: 236, weight: .ultraLight)).foregroundStyle(.tint)
        }
        .accessibilityHidden(true)
    }
}

private struct ChatPicture: View {
    var body: some View {
        VStack(spacing: 12) {
            bubble("When was my last blood test?", isMine: true)
            bubble("On 3 March, at your doctor’s.", isMine: false)
            bubble("When did my headaches start?", isMine: true)
            bubble("On 12 May. You noted six since then.", isMine: false)
        }
        .padding(16).frame(maxHeight: .infinity).background(.tint.opacity(0.12), in: .rect(cornerRadius: 28))
        .accessibilityElement(children: .combine)
    }

    private func bubble(_ text: LocalizedStringKey, isMine: Bool) -> some View {
        Text(text).font(.callout).padding(.horizontal, 14).padding(.vertical, 9)
            .foregroundStyle(isMine ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .background(isMine ? AnyShapeStyle(Brand.fill) : AnyShapeStyle(.background), in: .rect(cornerRadius: 18))
            .frame(maxWidth: .infinity, alignment: isMine ? .trailing : .leading)
    }
}

private struct LockPicture: View {
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 28).fill(.tint.opacity(0.12))
            VStack(spacing: 22) {
                Image(systemName: "lock.fill").font(.system(size: 84))
                HStack(spacing: 30) { Image(systemName: "faceid"); Image(systemName: "touchid") }.font(.system(size: 46))
            }
            .foregroundStyle(.tint)
        }
        .accessibilityHidden(true)
    }
}

private extension View {
    @ViewBuilder func pages() -> some View {
        #if os(iOS)
        tabViewStyle(.page(indexDisplayMode: .always))
        #else
        self
        #endif
    }
}

/// The one thing to know before the account exists.
struct PasskeyScreen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        StepPage(title: "Your passkey opens your records", symbol: "person.badge.key") {
            Text("Your passkey is the only key to your records. It is saved in your Apple account or password manager. If you lose that and all your phones, nobody can open your records, not even us.")
            Text("Anamnesis does not give medical advice.").font(.subheadline).foregroundStyle(.secondary)
        } actions: {
            AsyncButton { try await model.signUp() } label: { Wide("Continue") }.buttonStyle(.main)
        }
    }
}

/// Some password managers give the key only when the new passkey is used for the first time.
struct ConfirmPasskeyScreen: View {
    let confirm: @MainActor () async throws -> Void

    var body: some View {
        StepPage(title: "One more time, to unlock your records", symbol: "checkmark.circle", tint: .green) {
            Text("Your passkey is saved. Please use it once more.")
        } actions: {
            AsyncButton(action: confirm) { Wide("Continue") }.buttonStyle(.main)
        }
    }
}

/// After signing in with the passkey of another phone.
struct OfferPasskeyScreen: View {
    @Environment(AppModel.self) private var model
    @State private var needsConfirmation = false

    var body: some View {
        if needsConfirmation {
            ConfirmPasskeyScreen { try await model.confirmPasskey(); await model.enter() }
        } else {
            StepPage(title: "Add a passkey to this phone", symbol: "person.badge.key") {
                Text("Then you can sign in here without your other phone.")
            } actions: {
                AsyncButton {
                    if try await model.addPasskey() { await model.enter() } else { needsConfirmation = true }
                } label: { Wide("Add a passkey") }.buttonStyle(.main)
                AsyncButton { await model.enter() } label: { Wide("Not now") }.buttonStyle(.bordered)
            }
        }
    }
}
