#if SWIFT_PACKAGE && DEBUG
import AnamnesisKit
import SwiftUI

// The `#Preview` macro needs full Xcode, so this uses the older form that also builds with the Command Line Tools.
struct DemoPreviews: PreviewProvider {
    static var previews: some View {
        ForEach(ScreenCatalog.allCases, id: \.self) { screen in
            DemoScreen(screen: screen).previewDisplayName(screen.rawValue)
        }
    }
}

package struct DemoScreen: View {
    let screen: ScreenCatalog
    @State private var model = AppModel(settings: AppSettings(defaults: UserDefaults(suiteName: "demo-previews")!, defaultServer: URL(string: "https://demo.invalid")!), services: .demo())

    package init(screen: ScreenCatalog) { self.screen = screen }
    package var body: some View {
        Group { if model.phase == .starting { ProgressView() } else { screen.view(model: model) } }.task { await model.start() }
    }
}
#endif
