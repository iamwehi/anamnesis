#if DEMO || SWIFT_PACKAGE
import AnamnesisGlance
import AnamnesisKit
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import WidgetKit

/// Draws every widget in every state with invented data. A person has to look at the pictures.
@MainActor public enum WidgetPictures {
    public enum Look: String, CaseIterable, Sendable { case light, dark, tinted, large }
    private static let shapes: [(String, CGSize)] = [("small", .init(width: 158, height: 158)), ("medium", .init(width: 338, height: 158))]
    public struct Failure: Error {}

    /// Returns how many were drawn. Without a folder nothing is saved.
    @discardableResult public static func draw(_ look: Look, to folder: URL?) throws -> Int {
        var count = 0
        func picture(_ name: String, _ size: CGSize, _ look: Look, padding: CGFloat = 16, @ViewBuilder _ content: () -> some View) throws {
            let view = content().padding(padding).frame(width: size.width, height: size.height)
                .background(look == .dark ? Color(white: 0.11) : look == .tinted ? Color(red: 0.25, green: 0.3, blue: 0.4) : .white)
                .tint(look == .tinted ? .white : Brand.accent)
                .environment(\.colorScheme, look == .dark || look == .tinted ? .dark : .light)
                .environment(\.dynamicTypeSize, look == .large ? .accessibility5 : .large)
                .environment(\.widgetRenderingMode, look == .tinted ? .accented : .fullColor)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            guard let image = renderer.cgImage, image.width == Int(size.width * 2) else { throw Failure() }
            count += 1
            guard let folder else { return }
            let url = folder.appending(path: "\(look.rawValue)-\(name).png")
            guard let file = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { throw Failure() }
            CGImageDestinationAddImage(file, image, nil)
            guard CGImageDestinationFinalize(file) else { throw Failure() }
        }

        let now = Date.now, shown = GlanceSnapshot.sample(now: now)
        var hidden = shown, none = shown
        hidden.appointments[0].title = nil
        hidden.appointments[0].place = nil
        none.appointments = []
        for (name, size) in Self.shapes {
            for (state, reading) in [("names", GlanceReading.ready(shown)), ("hidden", .ready(hidden)), ("none", .ready(none)), ("old", .old)] {
                try picture("\(name)-\(state)", size, look) { Glance(reading, now: now, isSmall: name == "small") { _, label in Button {} label: { label } } }
            }
        }
        return count
    }
}

public struct WidgetPicturesView: View {
    let folder: URL
    @State private var result = ""
    public init(folder: URL) { self.folder = folder }
    public var body: some View {
        Text(verbatim: result).task {
            do {
                for look in WidgetPictures.Look.allCases { try WidgetPictures.draw(look, to: folder) }
                result = "Saved"
            } catch { result = "Failed" }
        }
    }
}
#endif
