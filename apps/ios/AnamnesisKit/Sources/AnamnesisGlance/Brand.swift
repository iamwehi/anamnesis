import SwiftUI

/// The teal of the app icon. One shade cannot be both: text on a dark background has to be light, and a button with a
/// white word has to be dark. `BrandTests` measures the contrast.
public enum Brand {
    public struct Shade: Sendable {
        public let red, green, blue: Double
        init(_ hex: UInt32) { (red, green, blue) = (Double(hex >> 16 & 255) / 255, Double(hex >> 8 & 255) / 255, Double(hex & 255) / 255) }
    }
    /// For words, icons and lines. The same as `AccentColor` in the app's assets.
    public static let accentShades = (light: Shade(0x006A62), dark: Shade(0x81D5CA))
    /// Behind white words.
    public static let fillShades = (light: Shade(0x006A62), dark: Shade(0x008379))

    public static let accent = color(accentShades)
    public static let fill = color(fillShades)

    private static func color(_ shades: (light: Shade, dark: Shade)) -> Color {
        #if os(iOS)
        Color(uiColor: UIColor { let shade = $0.userInterfaceStyle == .dark ? shades.dark : shades.light; return UIColor(red: shade.red, green: shade.green, blue: shade.blue, alpha: 1) })
        #else
        Color(nsColor: NSColor(name: nil) { let shade = $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? shades.dark : shades.light; return NSColor(red: shade.red, green: shade.green, blue: shade.blue, alpha: 1) })
        #endif
    }
}
