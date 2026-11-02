import CoreGraphics
import Foundation

enum MpAnimationFrameVisibility {
    static func ensureVisible(_ image: CGImage) -> CGImage {
        guard !hasVisiblePixels(image) else {
            return image
        }
        return fallbackImage(width: image.width, height: image.height) ?? image
    }

    private static func hasVisiblePixels(_ image: CGImage) -> Bool {
        let width = max(1, min(image.width, 32))
        let height = max(1, min(image.height, 32))
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(
            data: &bytes,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return true
        }
        context.interpolationQuality = .none
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return bytes.chunks(ofCount: 4).contains { px in
            px[3] > 0 && (px[0] > 8 || px[1] > 8 || px[2] > 8)
        }
    }

    private static func fallbackImage(width: Int, height: Int) -> CGImage? {
        let safeWidth = max(1, width)
        let safeHeight = max(1, height)
        var bytes = [UInt8](repeating: 0, count: safeWidth * safeHeight * 4)
        for y in 0..<safeHeight {
            for x in 0..<safeWidth {
                let offset = (y * safeWidth + x) * 4
                let centerX = Double(safeWidth) / 2.0
                let centerY = Double(safeHeight) / 2.0
                let radius = Double(min(safeWidth, safeHeight)) * 0.22
                let distance = hypot(Double(x) - centerX, Double(y) - centerY)
                if distance <= radius {
                    bytes[offset] = 255
                    bytes[offset + 1] = 255
                    bytes[offset + 2] = 255
                    bytes[offset + 3] = 220
                } else {
                    bytes[offset] = 71
                    bytes[offset + 1] = 118
                    bytes[offset + 2] = 208
                    bytes[offset + 3] = 255
                }
            }
        }
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else {
            return nil
        }
        return CGImage(
            width: safeWidth,
            height: safeHeight,
            bitsPerComponent: 8,
            bitsPerPixel: 32,
            bytesPerRow: safeWidth * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider,
            decode: nil,
            shouldInterpolate: false,
            intent: .defaultIntent
        )
    }
}

private extension Array {
    func chunks(ofCount count: Int) -> [[Element]] {
        stride(from: 0, to: self.count, by: count).map {
            Array(self[$0..<Swift.min($0 + count, self.count)])
        }
    }
}
