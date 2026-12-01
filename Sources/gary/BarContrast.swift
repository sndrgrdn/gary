import AppKit
import GaryCore

enum BarContrast {
    struct TextColors: Equatable {
        let foreground: RGBA
        let dim: RGBA
        let secondary: RGBA
    }

    static let columns = 48
    static let rows = 6
    static let aaaContrast = 7.0

    static func textColors(display: DisplayInfo, theme: Theme) -> TextColors? {
        guard let screen = NSScreen.screens.first(where: { $0.uuid == display.id }),
              let url = NSWorkspace.shared.desktopImageURL(for: screen),
              let image = NSImage(contentsOf: url),
              let pixels = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let foreground = theme.colors["foreground"],
              let background = theme.colors["background"]
        else { return nil }
        let strip = stripLuminance(of: pixels, display: display.frame.size, band: display.band)
        guard !strip.isEmpty else { return nil }
        return TextColors(
            foreground: bestTextColor(strip: strip, foreground: foreground, background: background),
            dim: adjusted(theme.colors["dim"] ?? foreground, strip: strip),
            secondary: adjusted(theme.colors["secondary"] ?? foreground, strip: strip),
        )
    }

    static func bestTextColor(strip: [Double], foreground: RGBA, background: RGBA) -> RGBA {
        let text = worstContrast(strip, foreground)
        let backdrop = worstContrast(strip, background)
        return adjusted(backdrop > text ? background : foreground, strip: strip)
    }

    static func adjusted(_ color: RGBA, strip: [Double]) -> RGBA {
        guard worstContrast(strip, color) < aaaContrast else { return color }
        let dark = mix(color, toward: RGBA(red: 0, green: 0, blue: 0), strip: strip)
        let light = mix(color, toward: RGBA(red: 1, green: 1, blue: 1), strip: strip)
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

    static func stripLuminance(of image: CGImage, display: CGSize, band: Double) -> [Double] {
        guard display.width > 0, display.height > 0, band > 0 else { return [] }
        let scale = max(display.width / CGFloat(image.width), display.height / CGFloat(image.height))
        let visible = display.height * scale
        let top = max(0, (CGFloat(image.height) - visible) / 2)
        let height = max(1, min(CGFloat(image.height) - top, band * scale))
        guard let crop = image.cropping(to: CGRect(x: 0, y: top, width: CGFloat(image.width), height: height)) else { return [] }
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
        guard worstContrast(strip, at(1)) >= aaaContrast else { return (at(1), 1) }
        var low = 0.0
        var high = 1.0
        for _ in 0..<20 {
            let middle = (low + high) / 2
            if worstContrast(strip, at(middle)) >= aaaContrast {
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
