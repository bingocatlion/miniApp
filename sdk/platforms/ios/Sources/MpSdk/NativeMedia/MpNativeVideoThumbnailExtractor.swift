import AVFoundation
import CoreGraphics
import Foundation
import ImageIO
#if canImport(MobileCoreServices)
import MobileCoreServices
#endif
import UniformTypeIdentifiers

public final class MpNativeVideoThumbnailExtractor {
    public init() {}

    public func extractThumbnailJson(requestJson: String) throws -> String {
        let request = try NativeVideoThumbnailRequest.parse(requestJson)
        guard request.input.kind == "local_file", let inputPath = request.input.localPath else {
            return failed(code: "invalid_request", message: "iOS native thumbnail extraction requires input.kind=local_file").toJson()
        }
        guard request.output.kind == "local_file", let outputPath = request.output.localPath else {
            return failed(code: "invalid_request", message: "iOS native thumbnail extraction requires output.kind=local_file").toJson()
        }
        guard Foundation.FileManager.default.fileExists(atPath: inputPath) else {
            return failed(code: "input_not_found", message: "Input video does not exist: \(inputPath)").toJson()
        }

        let inputURL = URL(fileURLWithPath: inputPath)
        let outputURL = URL(fileURLWithPath: outputPath)
        try? Foundation.FileManager.default.removeItem(at: outputURL)
        if let parent = outputURL.deletingLastPathComponent().path.nilIfEmpty {
            try? Foundation.FileManager.default.createDirectory(
                atPath: parent,
                withIntermediateDirectories: true
            )
        }

        do {
            let asset = AVURLAsset(url: inputURL)
            let generator = AVAssetImageGenerator(asset: asset)
            generator.appliesPreferredTrackTransform = true
            generator.requestedTimeToleranceBefore = .zero
            generator.requestedTimeToleranceAfter = .positiveInfinity
            let time = CMTime(milliseconds: request.options.timeMs)
            let image = try generator.copyCGImage(at: time, actualTime: nil)
            try encode(image, to: outputURL, options: request.options)
            let size = (try? Foundation.FileManager.default.attributesOfItem(atPath: outputURL.path)[.size] as? NSNumber)?.uint64Value ?? 0
            return NativeVideoThumbnailResult(
                status: .completed,
                inputPath: inputPath,
                outputPath: outputPath,
                outputSize: size,
                width: image.width,
                height: image.height,
                mimeType: request.options.format.mimeType,
                format: request.options.format,
                quality: request.options.clampedQuality,
                timeMs: request.options.timeMs
            ).toJson()
        } catch {
            try? Foundation.FileManager.default.removeItem(at: outputURL)
            return failed(code: "internal_error", message: error.localizedDescription).toJson()
        }
    }

    private func encode(
        _ image: CGImage,
        to outputURL: URL,
        options: NativeVideoThumbnailOptions
    ) throws {
        guard let destination = CGImageDestinationCreateWithURL(
            outputURL as CFURL,
            typeIdentifier(for: options.format) as CFString,
            1,
            nil
        ) else {
            throw MpNativeVideoThumbnailError.encodingFailed("Cannot create image destination")
        }
        let properties: [CFString: Any]
        switch options.format {
        case .jpg:
            properties = [
                kCGImageDestinationLossyCompressionQuality: Double(options.clampedQuality) / 100.0,
            ]
        case .png:
            properties = [:]
        }
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            throw MpNativeVideoThumbnailError.encodingFailed("Cannot finalize image destination")
        }
    }

    private func typeIdentifier(for format: NativeVideoThumbnailFormat) -> String {
        if #available(iOS 14.0, macOS 11.0, tvOS 14.0, watchOS 7.0, *) {
            switch format {
            case .jpg:
                return UTType.jpeg.identifier
            case .png:
                return UTType.png.identifier
            }
        }
        switch format {
        case .jpg:
            #if canImport(MobileCoreServices)
            return kUTTypeJPEG as String
            #else
            return "public.jpeg"
            #endif
        case .png:
            #if canImport(MobileCoreServices)
            return kUTTypePNG as String
            #else
            return "public.png"
            #endif
        }
    }

    private func failed(code: String, message: String) -> NativeVideoThumbnailResult {
        NativeVideoThumbnailResult(
            status: .failed,
            errorCode: code,
            message: message
        )
    }
}

enum MpNativeVideoThumbnailError: LocalizedError {
    case encodingFailed(String)

    var errorDescription: String? {
        switch self {
        case let .encodingFailed(message):
            return message
        }
    }
}

private extension CMTime {
    init(milliseconds: Int64) {
        self = CMTime(value: max(0, milliseconds), timescale: 1_000)
    }
}

private extension String {
    var nilIfEmpty: String? {
        isEmpty ? nil : self
    }
}
