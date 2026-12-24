import AnamnesisGlance
import Foundation
import Testing

/// WCAG: 4.5 for words, 3 for the shape of a button.
struct BrandTests {
    private typealias RGB = (Double, Double, Double)
    private func rgb(_ shade: Brand.Shade) -> RGB { (shade.red, shade.green, shade.blue) }
    private func light(_ color: RGB) -> Double {
        func linear(_ value: Double) -> Double { value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4) }
        return 0.2126 * linear(color.0) + 0.7152 * linear(color.1) + 0.0722 * linear(color.2)
    }
    private func contrast(_ a: RGB, _ b: RGB) -> Double {
        let (a, b) = (light(a), light(b))
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }
    private func mix(_ top: RGB, over base: RGB, _ share: Double) -> RGB {
        (top.0 * share + base.0 * (1 - share), top.1 * share + base.1 * (1 - share), top.2 * share + base.2 * (1 - share))
    }

    @Test func wordsAndButtonsHaveEnoughContrast() {
        let white: RGB = (1, 1, 1), black: RGB = (0, 0, 0)
        let grouped: RGB = (0.949, 0.949, 0.969), row: RGB = (0.110, 0.110, 0.118), sheet: RGB = (0.173, 0.173, 0.180)
        let light = rgb(Brand.accentShades.light), dark = rgb(Brand.accentShades.dark)
        for background in [white, grouped, mix(light, over: grouped, 0.14), mix(light, over: white, 0.18)] { #expect(contrast(light, background) >= 4.5) }
        for background in [black, row, sheet, mix(dark, over: row, 0.18)] { #expect(contrast(dark, background) >= 4.5) }
        for fill in [Brand.fillShades.light, Brand.fillShades.dark] { #expect(contrast(white, rgb(fill)) >= 4.5) }
        for background in [black, row] { #expect(contrast(rgb(Brand.fillShades.dark), background) >= 3) }
    }
}
