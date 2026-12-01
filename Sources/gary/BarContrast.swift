import AppKit
import GaryCore

enum BarContrast {
    struct Scrim: Equatable {
        let white: Bool
        let alpha: Double
    }

    struct Decision: Equatable {
        let color: RGBA
        let scrim: Scrim?
    }

    static let columns = 48
    static let rows = 6

    static func decide(display: DisplayInfo, theme: Theme) -> Decision? {
        guard let screen = NSScreen.screens.first(where: { $0.uuid == display.id }),
              let url = NSWorkspace.shared.desktopImageURL(for: screen),
              let image = NSImage(contentsOf: url),
              let pixels = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let foreground = theme.colors["foreground"],
              let background = theme.colors["background"]
        else { return nil }
        let strip = stripLuminance(of: pixels, topFraction: display.band / display.frame.height)
        guard !strip.isEmpty else { return nil }
        let color = bestTextColor(strip: strip, foreground: foreground, background: background)
        return Decision(color: color, scrim: scrim(strip: strip, foreground: color))
    }

    static func bestTextColor(strip: [Double], foreground: RGBA, background: RGBA) -> RGBA {
        let text = ratios(strip, color: foreground)
        let backdrop = ratios(strip, color: background)
        let textLow = quantile(text, 0.1)
        let backdropLow = quantile(backdrop, 0.1)
        if backdropLow > textLow || (backdropLow == textLow && sum(backdrop) > sum(text)) {
            return background
        }
        return foreground
    }

    static func scrim(strip: [Double], foreground: RGBA, target: Double = 4.5) -> Scrim? {
        guard !strip.isEmpty else { return nil }
        let text = luminance(foreground)
        let worst = quantile(ratios(strip, color: foreground), 0.1)
        guard worst < target else { return nil }
        let dark = Scrim(white: false, alpha: alpha(strip: strip, text: text, overlay: 0, target: target))
        let light = Scrim(white: true, alpha: alpha(strip: strip, text: text, overlay: 1, target: target))
        return dark.alpha <= light.alpha ? dark : light
    }

    static func linear(_ channel: Double) -> Double {
        channel <= 0.03928 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
    }

    static func gamma(_ linear: Double) -> Double {
        linear <= 0.0031308 ? linear * 12.92 : 1.055 * pow(linear, 1 / 2.4) - 0.055
    }

    static func luminance(_ color: RGBA) -> Double {
        0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)
    }

    static func contrast(_ first: Double, _ second: Double) -> Double {
        let high = max(first, second)
        let low = min(first, second)
        return (high + 0.05) / (low + 0.05)
    }

    static func stripLuminance(of image: CGImage, topFraction: Double) -> [Double] {
        let height = max(1, Int((Double(image.height) * topFraction).rounded()))
        guard let crop = image.cropping(to: CGRect(x: 0, y: 0, width: image.width, height: min(height, image.height))) else { return [] }
        var pixels = [UInt8](repeating: 0, count: columns * rows * 4)
        guard let context = CGContext(
            data: &pixels,
            width: columns,
            height: rows,
            bitsPerComponent: 8,
            bytesPerRow: columns * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue,
        ) else { return [] }
        context.interpolationQuality = .medium
        context.draw(crop, in: CGRect(x: 0, y: 0, width: columns, height: rows))
        return stride(from: 0, to: pixels.count, by: 4).map { index in
            let red = Double(pixels[index]) / 255
            let green = Double(pixels[index + 1]) / 255
            let blue = Double(pixels[index + 2]) / 255
            return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
        }
    }

    static func resultingContrast(strip: [Double], foreground: RGBA, scrim: Scrim) -> Double {
        let text = luminance(foreground)
        let overlay = scrim.white ? 1.0 : 0.0
        let values = strip.map { contrast(text, composite($0, overlay, scrim.alpha)) }.sorted()
        return quantile(values, 0.1)
    }

    private static func alpha(strip: [Double], text: Double, overlay: Double, target: Double) -> Double {
        func meets(_ alpha: Double) -> Bool {
            let values = strip.map { contrast(text, composite($0, overlay, alpha)) }.sorted()
            return quantile(values, 0.1) >= target
        }
        if meets(0) {
            return 0
        }
        guard meets(0.95) else { return 0.95 }
        var low = 0.0
        var high = 0.95
        for _ in 0..<20 {
            let middle = (low + high) / 2
            if meets(middle) {
                high = middle
            } else {
                low = middle
            }
        }
        return high
    }

    private static func composite(_ value: Double, _ overlay: Double, _ alpha: Double) -> Double {
        linear(gamma(value) * (1 - alpha) + overlay * alpha)
    }

    private static func ratios(_ strip: [Double], color: RGBA) -> [Double] {
        let text = luminance(color)
        return strip.map { contrast(text, $0) }.sorted()
    }

    private static func quantile(_ values: [Double], _ fraction: Double) -> Double {
        values[min(values.count - 1, max(0, Int(Double(values.count) * fraction)))]
    }

    private static func sum(_ values: [Double]) -> Double {
        values.reduce(0, +)
    }
}

extension Notification.Name {
    static let garyWallpaperChanged = Notification.Name("GaryWallpaperChanged")
}
