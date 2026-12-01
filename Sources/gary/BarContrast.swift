import AppKit
import GaryCore

enum BarContrast {
    static let columns = 48
    static let rows = 6
    static let target = 7.0 // WCAG AAA for normal text.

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

    static func bestTextColor(strip: [Double], foreground: RGBA, background: RGBA) -> RGBA {
        let text = worstContrast(strip, foreground)
        let backdrop = worstContrast(strip, background)
        let theme = backdrop > text ? background : foreground
        let themeContrast = max(text, backdrop)
        guard themeContrast < target else { return theme }
        let dark = mix(theme, toward: RGBA(red: 0, green: 0, blue: 0), strip: strip)
        let light = mix(theme, toward: RGBA(red: 1, green: 1, blue: 1), strip: strip)
        // On a mid-tone strip neither endpoint may reach the target, so take the closer one.
        if dark.amount == 1, light.amount == 1 {
            return worstContrast(strip, light.color) >= worstContrast(strip, dark.color) ? light.color : dark.color
        }
        return dark.amount <= light.amount ? dark.color : light.color
    }

    static func worstContrast(_ strip: [Double], _ color: RGBA) -> Double {
        quantile(ratios(strip, color: color), 0.1)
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

    private static func mix(_ color: RGBA, toward other: RGBA, strip: [Double]) -> (color: RGBA, amount: Double) {
        func at(_ amount: Double) -> RGBA {
            color.mixed(with: other, amount)
        }
        guard worstContrast(strip, at(1)) >= target else { return (at(1), 1) }
        var low = 0.0
        var high = 1.0
        for _ in 0..<20 {
            let middle = (low + high) / 2
            if worstContrast(strip, at(middle)) >= target {
                high = middle
            } else {
                low = middle
            }
        }
        return (at(high), high)
    }

    private static func ratios(_ strip: [Double], color: RGBA) -> [Double] {
        let text = luminance(color)
        return strip.map { contrast(text, $0) }.sorted()
    }

    private static func quantile(_ values: [Double], _ fraction: Double) -> Double {
        values[min(values.count - 1, max(0, Int(Double(values.count) * fraction)))]
    }
}

extension Notification.Name {
    static let garyWallpaperChanged = Notification.Name("GaryWallpaperChanged")
}
