import AppKit
import GaryCore

enum BarContrast {
    static let columns = 48
    static let rows = 6

    static func textColor(display: DisplayInfo, theme: Theme) -> RGBA? {
        guard let screen = NSScreen.screens.first(where: { $0.uuid == display.id }),
              let url = NSWorkspace.shared.desktopImageURL(for: screen),
              let image = NSImage(contentsOf: url),
              let pixels = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let foreground = theme.colors["foreground"],
              let background = theme.colors["background"]
        else { return nil }
        let strip = stripLuminance(of: pixels, topFraction: display.band / display.frame.height)
        guard !strip.isEmpty else { return nil }
        return bestTextColor(strip: strip, foreground: foreground, background: background)
    }

    static let target = 4.5

    static func bestTextColor(strip: [Double], foreground: RGBA, background: RGBA) -> RGBA {
        let text = ratios(strip, color: foreground)
        let backdrop = ratios(strip, color: background)
        let textLow = quantile(text, 0.1)
        let backdropLow = quantile(backdrop, 0.1)
        let theme = if backdropLow > textLow || (backdropLow == textLow && sum(backdrop) > sum(text)) {
            background
        } else {
            foreground
        }
        guard quantile(ratios(strip, color: theme), 0.1) < target else { return theme }
        let white = RGBA(red: 1, green: 1, blue: 1)
        let black = RGBA(red: 0, green: 0, blue: 0)
        return quantile(ratios(strip, color: white), 0.1) >= quantile(ratios(strip, color: black), 0.1) ? white : black
    }

    static func linear(_ channel: Double) -> Double {
        channel <= 0.03928 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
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
