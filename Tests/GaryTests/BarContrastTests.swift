import CoreGraphics
import Foundation
@testable import gary
import GaryCore
import Testing

@MainActor
struct BarContrastTests {
    private let white = RGBA(red: 1, green: 1, blue: 1)
    private let black = RGBA(red: 0, green: 0, blue: 0)

    @Test func `the theme colour with the better contrast wins`() {
        #expect(BarContrast.bestTextColor(strip: Array(repeating: 0, count: 288), foreground: white, background: black) == white)
        #expect(BarContrast.bestTextColor(strip: Array(repeating: 1, count: 288), foreground: white, background: black) == black)
    }

    @Test func `a mostly dark strip keeps white text when the bright part is under a tenth`() {
        let strip = Array(repeating: 0.05, count: 268) + Array(repeating: 0.9, count: 20)
        #expect(BarContrast.bestTextColor(strip: strip, foreground: white, background: black) == white)
    }

    @Test func `theme text under the target is tinted toward white`() throws {
        let strip = Array(repeating: 0.03, count: 288)
        let theme = try #require(RGBA(hex: "#a9b1d6"))
        let background = try #require(RGBA(hex: "#1a1b26"))
        let result = BarContrast.bestTextColor(strip: strip, foreground: theme, background: background)
        #expect(BarContrast.worstContrast(strip, result) >= BarContrast.aaaContrast - 0.001)
        #expect(result.red > theme.red)
    }

    @Test func `theme text under the target is shaded toward black`() throws {
        let strip = Array(repeating: 0.3, count: 288)
        let theme = try #require(RGBA(hex: "#a9b1d6"))
        let background = try #require(RGBA(hex: "#1a1b26"))
        let result = BarContrast.bestTextColor(strip: strip, foreground: theme, background: background)
        #expect(BarContrast.worstContrast(strip, result) >= BarContrast.aaaContrast - 0.001)
        #expect(BarContrast.luminance(result) < BarContrast.luminance(background))
    }

    @Test func `a mid-grey strip takes the closer endpoint`() throws {
        let strip = Array(repeating: 0.17, count: 288)
        let theme = try #require(RGBA(hex: "#a9b1d6"))
        let background = try #require(RGBA(hex: "#1a1b26"))
        #expect(BarContrast.bestTextColor(strip: strip, foreground: theme, background: background) == white)
    }

    @Test func `a dim colour under the target is adjusted too`() throws {
        let strip = Array(repeating: 0.3, count: 288)
        let dim = try #require(RGBA(hex: "#5a5f7a"))
        let result = BarContrast.adjusted(dim, strip: strip)
        #expect(BarContrast.worstContrast(strip, result) >= BarContrast.aaaContrast - 0.001)
    }

    @Test func `the top of the image is sampled`() throws {
        let context = try #require(CGContext(
            data: nil, width: 4, height: 8, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue,
        ))
        context.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 4, width: 4, height: 4))
        let image = try #require(context.makeImage())
        let strip = BarContrast.stripLuminance(of: image, display: CGSize(width: 4, height: 8), band: 4)
        #expect(strip.count == BarContrast.columns * BarContrast.rows)
        #expect(strip.allSatisfy { abs($0 - 1) < 0.01 })
    }

    @Test func `a text override sets the foreground and its secondary colours`() throws {
        let theme = try #require(try? Theme.parse(
            JSON.parse(Data(contentsOf: URL(fileURLWithPath: #filePath)
                    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                    .appending(path: "Resources/theme.json"))),
            palette: Palette(nil, system: .dark),
        ).inBar)
        let foreground = try #require(RGBA(hex: "#102030"))
        let dim = try #require(RGBA(hex: "#202830"))
        let secondary = try #require(RGBA(hex: "#303840"))
        let updated = theme.withText(foreground: foreground, dim: dim, secondary: secondary)
        #expect(updated.colors["foreground"] == foreground)
        #expect(updated.colors["dim"] == dim)
        #expect(updated.colors["secondary"] == secondary)
    }
}
