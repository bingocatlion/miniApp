import XCTest
import AVFoundation
@testable import MpSdk

final class NativeVideoCompressorTests: XCTestCase {
    func testNativeVideoCompressionRequestParsesJson() throws {
        let json = """
        {
          "input": {"kind": "local_file", "local_path": "/tmp/input.mov"},
          "output": {"kind": "local_file", "local_path": "/tmp/output.mp4"},
          "options": {
            "quality": "medium",
            "is_min_bitrate_check_enabled": true,
            "video_bitrate_mbps": 5,
            "disable_audio": false,
            "max_width": 720,
            "max_height": 1280,
            "output_container": "mp4"
          }
        }
        """

        let request = try NativeVideoCompressionRequest.parse(json)

        XCTAssertEqual(request.input.localPath, "/tmp/input.mov")
        XCTAssertEqual(request.output.localPath, "/tmp/output.mp4")
        XCTAssertEqual(request.options.quality, .medium)
        XCTAssertEqual(request.options.videoBitrateMbps, 5)
        XCTAssertEqual(request.options.maxWidth, 720)
        XCTAssertEqual(request.options.maxHeight, 1280)
    }

    func testNativeVideoCompressionRequestUsesDefaultOptions() throws {
        let json = """
        {
          "input": {"kind": "local_file", "local_path": "/tmp/input.mov"},
          "output": {"kind": "local_file", "local_path": "/tmp/output.mp4"},
          "options": {"quality": "medium", "disable_audio": false, "output_container": "mp4"}
        }
        """

        let request = try NativeVideoCompressionRequest.parse(json)

        XCTAssertEqual(request.options.quality, .medium)
        XCTAssertEqual(request.options.isMinBitrateCheckEnabled, true)
        XCTAssertEqual(request.options.videoBitrateMbps, nil)
        XCTAssertEqual(request.options.disableAudio, false)
        XCTAssertEqual(request.options.keepOriginalResolution, false)
        XCTAssertEqual(request.options.maxWidth, nil)
        XCTAssertEqual(request.options.maxHeight, nil)
        XCTAssertEqual(request.options.outputContainer, "mp4")
    }

    func testNativeVideoCompressionRequestParsesResolutionPreset() throws {
        let json = """
        {
          "input": {"kind": "local_file", "local_path": "/tmp/input.mov"},
          "output": {"kind": "local_file", "local_path": "/tmp/output.mp4"},
          "options": {"resolution_preset": "720p", "quality": "medium"}
        }
        """

        let request = try NativeVideoCompressionRequest.parse(json)

        XCTAssertEqual(request.options.resolutionPreset, .p720)
        XCTAssertEqual(request.options.resolutionPreset?.maxWidth, 1280)
        XCTAssertEqual(request.options.resolutionPreset?.maxHeight, 720)
    }

    func testNativeVideoCompressionResolutionPresetHonorsPriority() throws {
        let presetOptions = NativeVideoCompressionOptions(resolutionPreset: .p480)
        XCTAssertEqual(NativeVideoCompressionSizing.targetSize(for: presetOptions), CGSize(width: 854, height: 480))

        let explicitOptions = NativeVideoCompressionOptions(
            keepOriginalResolution: false,
            maxWidth: 320,
            maxHeight: 240,
            resolutionPreset: .p1080
        )
        XCTAssertEqual(NativeVideoCompressionSizing.targetSize(for: explicitOptions), CGSize(width: 320, height: 240))

        let originalOptions = NativeVideoCompressionOptions(
            keepOriginalResolution: true,
            resolutionPreset: .p720
        )
        XCTAssertNil(NativeVideoCompressionSizing.targetSize(for: originalOptions))
    }

    func testNativeVideoCompressionCopiesWhenSourceQualityIsBelowSelectedTarget() throws {
        let options = NativeVideoCompressionOptions(
            quality: .high,
            isMinBitrateCheckEnabled: true,
            resolutionPreset: .p720
        )

        let decision = NativeVideoCompressionQualityPolicy.skipDecision(
            sourceBitrate: 1_500_000,
            sourceWidth: 640,
            sourceHeight: 360,
            options: options
        )

        XCTAssertEqual(decision, .copySource(reason: .sourceQualityBelowTarget))
    }

    func testNativeVideoCompressionContinuesWhenPresetCanActuallyReduceQuality() throws {
        let options = NativeVideoCompressionOptions(
            quality: .medium,
            isMinBitrateCheckEnabled: true,
            resolutionPreset: .p480
        )

        let decision = NativeVideoCompressionQualityPolicy.skipDecision(
            sourceBitrate: 8_000_000,
            sourceWidth: 1920,
            sourceHeight: 1080,
            options: options
        )

        XCTAssertEqual(decision, .encode)
    }

    func testNativeVideoCompressorCapabilitiesJson() throws {
        let compressor = MpNativeVideoCompressor()
        let json = compressor.probeCapabilitiesJson()
        let data = try XCTUnwrap(json.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])

        XCTAssertEqual(value["engine"] as? String, "native-light-compressor")
        XCTAssertEqual(value["platform"] as? String, "ios")
        XCTAssertNotNil(value["available"])
        XCTAssertEqual(value["video_codec"] as? String, "h264")
        XCTAssertEqual(value["sdk_core_media_default"] as? String, "linked-ffmpeg")
        XCTAssertEqual(value["engine_role"] as? String, "optional-native")
    }

    func testNativeVideoThumbnailRequestParsesJpgQualityAndExtractionTime() throws {
        let json = """
        {
          "input": {"kind": "local_file", "local_path": "/tmp/compressed.mp4"},
          "output": {"kind": "local_file", "local_path": "/tmp/cover.jpg"},
          "options": {"format": "jpg", "quality": 72, "time_ms": 500}
        }
        """

        let request = try NativeVideoThumbnailRequest.parse(json)

        XCTAssertEqual(request.input.localPath, "/tmp/compressed.mp4")
        XCTAssertEqual(request.output.localPath, "/tmp/cover.jpg")
        XCTAssertEqual(request.options.format, .jpg)
        XCTAssertEqual(request.options.format.mimeType, "image/jpeg")
        XCTAssertEqual(request.options.clampedQuality, 72)
        XCTAssertEqual(request.options.timeMs, 500)
    }

    func testPlatformMediaProcessorCoverOptionsAcceptRustAndAppJsonKeys() throws {
        let rustOptions = MpIOSPlatformMediaProcessorOptions.thumbnailOptions([
            "cover_format": "png",
            "cover_quality": 72,
            "cover_time_ms": 500,
        ])
        XCTAssertEqual(rustOptions["format"] as? String, "png")
        XCTAssertEqual(rustOptions["quality"] as? Int, 72)
        XCTAssertEqual(rustOptions["time_ms"] as? Int64, 500)
        XCTAssertEqual(
            MpIOSPlatformMediaProcessorOptions.coverMimeType(["cover_format": "png"]),
            "image/png"
        )

        let appOptions = MpIOSPlatformMediaProcessorOptions.thumbnailOptions([
            "format": "jpg",
            "quality": 63,
            "time_ms": 1200,
        ])
        XCTAssertEqual(appOptions["format"] as? String, "jpg")
        XCTAssertEqual(appOptions["quality"] as? Int, 63)
        XCTAssertEqual(appOptions["time_ms"] as? Int64, 1200)
    }

    func testSdkFfmpegVideoEditorDemoRequestJsonUsesCachedFileInput() throws {
        let json = try MpFfmpegVideoEditorRequestBuilder.requestJson(
            op: "transcode",
            inputFileId: "ios-demo-video",
            quality: "high",
            resolutionPreset: "480p"
        )

        let data = try XCTUnwrap(json.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let input = try XCTUnwrap(value["input"] as? [String: Any])
        let options = try XCTUnwrap(value["options"] as? [String: Any])

        XCTAssertEqual(value["op"] as? String, "transcode")
        XCTAssertEqual(input["kind"] as? String, "cached_file")
        XCTAssertEqual(input["file_id"] as? String, "ios-demo-video")
        XCTAssertEqual(options["video_codec"] as? String, "h264")
        XCTAssertEqual(options["audio_codec"] as? String, "copy")
        XCTAssertEqual(options["container"] as? String, "mp4")
        XCTAssertEqual(options["quality"] as? String, "high")
        XCTAssertEqual(options["resolution_preset"] as? String, "480p")
        XCTAssertEqual(options["is_min_bitrate_check_enabled"] as? Bool, true)
    }

    func testSdkFfmpegVideoEditorDemoRequestJsonSupportsLocalFileInput() throws {
        let json = try MpFfmpegVideoEditorRequestBuilder.requestJson(
            op: "transcode",
            inputLocalPath: "/tmp/demos_video.mov",
            quality: "medium",
            resolutionPreset: "720p",
            audioCodec: "none"
        )

        let data = try XCTUnwrap(json.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let input = try XCTUnwrap(value["input"] as? [String: Any])
        let options = try XCTUnwrap(value["options"] as? [String: Any])

        XCTAssertEqual(value["op"] as? String, "transcode")
        XCTAssertEqual(input["kind"] as? String, "local_file")
        XCTAssertEqual(input["local_path"] as? String, "/tmp/demos_video.mov")
        XCTAssertEqual(options["video_codec"] as? String, "h264")
        XCTAssertEqual(options["audio_codec"] as? String, "none")
        XCTAssertEqual(options["container"] as? String, "mp4")
    }

    func testSdkFfmpegVideoEditorDemoRequestJsonSupportsExportMp4Compression() throws {
        let json = try MpFfmpegVideoEditorRequestBuilder.requestJson(
            op: "export_mp4",
            inputFileId: "ios-demo-video",
            quality: "medium",
            resolutionPreset: "720p"
        )

        let data = try XCTUnwrap(json.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let options = try XCTUnwrap(value["options"] as? [String: Any])

        XCTAssertEqual(value["op"] as? String, "export_mp4")
        XCTAssertEqual(options["video_codec"] as? String, "h264")
        XCTAssertEqual(options["audio_codec"] as? String, "copy")
        XCTAssertEqual(options["container"] as? String, "mp4")
        XCTAssertEqual(options["quality"] as? String, "medium")
        XCTAssertEqual(options["resolution_preset"] as? String, "720p")
    }

    func testSdkFfmpegVideoEditorPlanFallsBackToVp9WebmWhenH264EncoderIsMissing() throws {
        let plan = try MpFfmpegVideoEditorRequestBuilder.plan(
            preferredOp: "scale",
            inputFileId: "ios-demo-video",
            quality: "medium",
            resolutionPreset: "720p",
            capabilities: MpFfmpegVideoEditorRequestBuilder.Capabilities(
                linked: true,
                hasH264Encoder: false,
                hasLibx264Encoder: false,
                hasH264VideoToolboxEncoder: false,
                hasLibvpxVp9Encoder: true
            )
        )

        let data = try XCTUnwrap(plan.requestJson.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let options = try XCTUnwrap(value["options"] as? [String: Any])

        XCTAssertEqual(plan.op, "export_webm")
        XCTAssertEqual(plan.container, "webm")
        XCTAssertEqual(plan.videoCodec, "vp9")
        XCTAssertEqual(plan.fallbackReason, "H.264 encoder unavailable; falling back to libvpx-vp9 WebM export")
        XCTAssertEqual(value["op"] as? String, "export_webm")
        XCTAssertEqual(options["video_codec"] as? String, "vp9")
        XCTAssertEqual(options["audio_codec"] as? String, "none")
        XCTAssertEqual(options["container"] as? String, "webm")
    }

    func testSdkFfmpegVideoEditorPlanKeepsH264WhenEncoderIsAvailable() throws {
        let plan = try MpFfmpegVideoEditorRequestBuilder.plan(
            preferredOp: "transcode",
            inputFileId: "ios-demo-video",
            quality: "high",
            resolutionPreset: "480p",
            capabilities: MpFfmpegVideoEditorRequestBuilder.Capabilities(
                linked: true,
                hasH264Encoder: true,
                hasLibx264Encoder: false,
                hasH264VideoToolboxEncoder: false,
                hasLibvpxVp9Encoder: true
            )
        )

        let data = try XCTUnwrap(plan.requestJson.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let options = try XCTUnwrap(value["options"] as? [String: Any])

        XCTAssertEqual(plan.op, "transcode")
        XCTAssertEqual(plan.container, "mp4")
        XCTAssertEqual(plan.videoCodec, "h264")
        XCTAssertNil(plan.fallbackReason)
        XCTAssertEqual(value["op"] as? String, "transcode")
        XCTAssertEqual(options["video_codec"] as? String, "h264")
        XCTAssertEqual(options["audio_codec"] as? String, "none")
        XCTAssertEqual(options["container"] as? String, "mp4")
    }

    func testNativeVideoCompressorCompressesDemoVideoWhenFixtureExists() throws {
        #if os(iOS) || os(tvOS)
        if #available(iOS 14.0, tvOS 14.0, *) {
            let input = URL(fileURLWithPath: "/Volumes/KIOXIA/Mp/demos/demos_video.mov")
            try XCTSkipUnless(
                Foundation.FileManager.default.fileExists(atPath: input.path),
                "Demo video fixture is not available at \(input.path)"
            )
            let output = Foundation.FileManager.default.temporaryDirectory
                .appendingPathComponent("mp-native-compressed-\(UUID().uuidString).mp4")
            try? Foundation.FileManager.default.removeItem(at: output)

            let requestJson = """
            {
              "input": {"kind": "local_file", "local_path": "\(input.path)"},
              "output": {"kind": "local_file", "local_path": "\(output.path)"},
              "options": {"quality": "medium", "disable_audio": false, "output_container": "mp4"}
            }
            """

            let expectation = expectation(description: "native video compression completion")
            var resultValue: [String: Any] = [:]
            var maxProgress = 0.0
            let compressor = MpNativeVideoCompressor()
            _ = try compressor.startCompressionJson(
                requestJson: requestJson,
                onProgress: { progressJson in
                    let data = Data(progressJson.utf8)
                    let value = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
                    maxProgress = max(maxProgress, (value["progress"] as? NSNumber)?.doubleValue ?? 0.0)
                },
                completion: { resultJson in
                    let data = Data(resultJson.utf8)
                    resultValue = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
                    expectation.fulfill()
                }
            )

            wait(for: [expectation], timeout: 120)
            XCTAssertEqual(resultValue["engine"] as? String, "native-light-compressor")
            XCTAssertEqual(resultValue["status"] as? String, "completed")
            XCTAssertTrue(Foundation.FileManager.default.fileExists(atPath: output.path))
            XCTAssertGreaterThan((resultValue["output_size"] as? NSNumber)?.uint64Value ?? 0, 0)
            XCTAssertLessThanOrEqual(maxProgress, 100.0)
            XCTAssertGreaterThan((resultValue["width"] as? NSNumber)?.intValue ?? 0, 0)
            XCTAssertGreaterThan((resultValue["height"] as? NSNumber)?.intValue ?? 0, 0)
            XCTAssertEqual(resultValue["video_codec"] as? String, "h264")
            XCTAssertEqual(try readVideoTrackCodec(output), "h264")
            try? Foundation.FileManager.default.removeItem(at: output)
        } else {
            throw XCTSkip("Native video compression requires iOS/tvOS 14 or newer")
        }
        #else
        throw XCTSkip("Native video compression runtime test only runs on iOS/tvOS")
        #endif
    }

    func testNativeVideoThumbnailExtractorExtractsDemoCoverWhenFixtureExists() throws {
        #if os(iOS) || os(tvOS)
        let input = URL(fileURLWithPath: "/Volumes/KIOXIA/Mp/demos/demos_video.mov")
        try XCTSkipUnless(
            Foundation.FileManager.default.fileExists(atPath: input.path),
            "Demo video fixture is not available at \(input.path)"
        )
        let output = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("mp-native-cover-\(UUID().uuidString).jpg")
        try? Foundation.FileManager.default.removeItem(at: output)

        let requestJson = """
        {
          "input": {"kind": "local_file", "local_path": "\(input.path)"},
          "output": {"kind": "local_file", "local_path": "\(output.path)"},
          "options": {"format": "jpg", "quality": 72, "time_ms": 0}
        }
        """

        let resultJson = try MpNativeVideoThumbnailExtractor()
            .extractThumbnailJson(requestJson: requestJson)
        let data = try XCTUnwrap(resultJson.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(value["engine"] as? String, "native-thumbnail")
        XCTAssertEqual(value["status"] as? String, "completed")
        XCTAssertTrue(Foundation.FileManager.default.fileExists(atPath: output.path))
        XCTAssertGreaterThan((value["output_size"] as? NSNumber)?.uint64Value ?? 0, 0)
        XCTAssertGreaterThan((value["width"] as? NSNumber)?.intValue ?? 0, 0)
        XCTAssertGreaterThan((value["height"] as? NSNumber)?.intValue ?? 0, 0)
        try? Foundation.FileManager.default.removeItem(at: output)
        #else
        throw XCTSkip("Native video thumbnail runtime test only runs on iOS/tvOS")
        #endif
    }

    private func readVideoTrackCodec(_ url: URL) throws -> String? {
        let asset = AVURLAsset(url: url)
        let track = try XCTUnwrap(asset.tracks(withMediaType: .video).first)
        let description = try XCTUnwrap(track.formatDescriptions.first)
        let subtype = CMFormatDescriptionGetMediaSubType(description as! CMFormatDescription)
        switch subtype {
        case kCMVideoCodecType_H264:
            return "h264"
        case kCMVideoCodecType_HEVC:
            return "hevc"
        default:
            return nil
        }
    }
}
