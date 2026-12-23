import SwiftUI

/// Buttons fixed at the bottom. At accessibility text sizes they would hide what the user has to read,
/// so there they follow the text and scroll with it.
struct ActionPage<Content: View, Actions: View>: View {
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        ScrollView {
            content()
            if size.isAccessibilitySize { bar }
        }
        .safeAreaInset(edge: .bottom) {
            if !size.isAccessibilitySize { bar.background(.bar) }
        }
    }

    private var bar: some View {
        VStack(spacing: 12, content: actions).controlSize(.large).padding(.horizontal, 24).padding(.vertical, 12).readableWidth()
    }
}
