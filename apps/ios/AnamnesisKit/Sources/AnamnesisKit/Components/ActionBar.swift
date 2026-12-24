import AnamnesisGlance
import SwiftUI

/// Buttons fixed at the bottom. At accessibility text sizes they would hide what the user has to read,
/// so there they follow the text and scroll with it. `alwaysVisible` is for a list that can be long.
struct ActionPage<Content: View, Actions: View>: View {
    var alwaysVisible = false
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        ScrollView {
            content()
            if !isFixed { bar }
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom) {
            if isFixed { bar.dynamicTypeSize(...DynamicTypeSize.accessibility2).background(.bar) }
        }
    }

    private var isFixed: Bool { alwaysVisible || !size.isAccessibilitySize }

    private var bar: some View {
        VStack(spacing: 12, content: actions).controlSize(.large).padding(.horizontal, 24).padding(.vertical, 12).readableWidth()
    }
}

/// The one main action of a page: a white word on the teal that is dark enough for it.
struct MainButtonStyle: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(configuration).buttonStyle(.borderedProminent).tint(Brand.fill)
    }
}
extension PrimitiveButtonStyle where Self == MainButtonStyle {
    static var main: MainButtonStyle { MainButtonStyle() }
}
