import AppKit
import GaryCore

nonisolated enum BarMist {
    static let columns = 48
    static let rows = 6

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

    static func needsMist(strip: [Double], foreground: RGBA) -> Bool {
        guard !strip.isEmpty else { return false }
        let text = luminance(foreground)
        let ratios = strip.map { contrast(text, $0) }.sorted()
        let p10 = ratios[percentile(0.1, of: ratios.count)]
        let p50 = ratios[percentile(0.5, of: ratios.count)]
        return p10 < 2.2 || (p10 < 3.2 && p50 < 4.5)
    }

    private static func percentile(_ fraction: Double, of count: Int) -> Int {
        min(count - 1, max(0, Int(Double(count) * fraction)))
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
}

extension Notification.Name {
    static let garyWallpaperChanged = Notification.Name("GaryWallpaperChanged")
}
