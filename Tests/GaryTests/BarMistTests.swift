import CoreGraphics
@testable import gary
import GaryCore
import Testing

struct BarMistTests {
    private let white = RGBA(red: 1, green: 1, blue: 1)
    private let black = RGBA(red: 0, green: 0, blue: 0)

    @Test func `text that contrasts with the strip needs no mist`() {
        #expect(!BarMist.needsMist(strip: Array(repeating: 0, count: 288), foreground: white))
        #expect(!BarMist.needsMist(strip: Array(repeating: 1, count: 288), foreground: black))
    }

    @Test func `text that sits close to the strip gets a mist`() {
        #expect(BarMist.needsMist(strip: Array(repeating: 1, count: 288), foreground: white))
        #expect(BarMist.needsMist(strip: Array(repeating: 0.9, count: 288), foreground: white))
    }

    @Test func `a dark patch on a strip with enough median contrast keeps no mist`() {
        let strip = Array(repeating: 0.34, count: 40) + Array(repeating: 0.16, count: 248)
        #expect(!BarMist.needsMist(strip: strip, foreground: white))
    }

    @Test func `a mostly dim strip gets a mist even when its darkest part is not`() {
        let strip = Array(repeating: 0.34, count: 200) + Array(repeating: 0.16, count: 88)
        #expect(BarMist.needsMist(strip: strip, foreground: white))
    }

    @Test func `an empty strip leaves the bar clear`() {
        #expect(!BarMist.needsMist(strip: [], foreground: white))
    }

    @Test func `a white image sample reads as white`() throws {
        let context = try #require(CGContext(
            data: nil, width: 4, height: 4, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue,
        ))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        let image = try #require(context.makeImage())
        let strip = BarMist.stripLuminance(of: image, topFraction: 0.5)
        #expect(strip.count == BarMist.columns * BarMist.rows)
        #expect(strip.allSatisfy { abs($0 - 1) < 0.01 })
    }
}
