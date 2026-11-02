import XCTest
@testable import MpSdk

final class MpFileResourceFacadeNativeVideoTests: XCTestCase {
    func testNativeCompressedUploadRequestUsesLightCompressorLocalFileOutput() throws {
        let json = try MpFileResourceFacade.nativeVideoCompressionRequestJson(
            inputPath: "/tmp/input.mov",
            outputPath: "/tmp/output.mp4",
            compressionOptionsJson: #"{"quality":"low","resolution_preset":"480p","disable_audio":true}"#
        )

        let data = try XCTUnwrap(json.data(using: .utf8))
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let input = try XCTUnwrap(root["input"] as? [String: Any])
        let output = try XCTUnwrap(root["output"] as? [String: Any])
        let options = try XCTUnwrap(root["options"] as? [String: Any])

        XCTAssertEqual(input["kind"] as? String, "local_file")
        XCTAssertEqual(input["local_path"] as? String, "/tmp/input.mov")
        XCTAssertEqual(output["kind"] as? String, "local_file")
        XCTAssertEqual(output["local_path"] as? String, "/tmp/output.mp4")
        XCTAssertEqual(options["quality"] as? String, "low")
        XCTAssertEqual(options["resolution_preset"] as? String, "480p")
        XCTAssertEqual(options["disable_audio"] as? Bool, true)
        XCTAssertEqual(options["output_container"] as? String, "mp4")
    }

    func testNativeCompressedUploadStripsRustTranscodeOptionsBeforeSdkUpload() throws {
        let sanitized = try MpFileResourceFacade.uploadOptionsWithoutRustTranscode(
            #"{"cover":{"cover_quality":72},"transcode":{"policy":"ForceSdkFfmpeg"}}"#
        )

        let sanitizedValue = try XCTUnwrap(sanitized)
        let data = try XCTUnwrap(sanitizedValue.data(using: .utf8))
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let cover = try XCTUnwrap(root["cover"] as? [String: Any])
        XCTAssertNil(root["transcode"])
        XCTAssertEqual(cover["cover_quality"] as? Int, 72)
    }

    func testNativeCoverExtractionRequestUsesCompressedVideoOutput() throws {
        let json = try MpFileResourceFacade.nativeVideoThumbnailRequestJson(
            inputPath: "/tmp/compressed.mp4",
            outputPath: "/tmp/cover.jpg",
            thumbnailOptionsJson: #"{"format":"jpg","quality":72,"time_ms":500}"#
        )

        let data = try XCTUnwrap(json.data(using: .utf8))
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let input = try XCTUnwrap(root["input"] as? [String: Any])
        let output = try XCTUnwrap(root["output"] as? [String: Any])
        let options = try XCTUnwrap(root["options"] as? [String: Any])

        XCTAssertEqual(input["kind"] as? String, "local_file")
        XCTAssertEqual(input["local_path"] as? String, "/tmp/compressed.mp4")
        XCTAssertEqual(output["kind"] as? String, "local_file")
        XCTAssertEqual(output["local_path"] as? String, "/tmp/cover.jpg")
        XCTAssertEqual(options["format"] as? String, "jpg")
        XCTAssertEqual(options["quality"] as? Int, 72)
        XCTAssertEqual(options["time_ms"] as? Int, 500)
    }

    func testNativeCompressionProgressIsForwardedToSdkProgressListener() {
        let listener = RecordingProgressListener()

        MpFileResourceFacade.forwardNativeCompressionProgress(
            #"{"status":"running","progress":42.7}"#,
            progressListener: listener
        )

        XCTAssertEqual(listener.progressCurrent, [42])
        XCTAssertEqual(listener.progressTotal, [100])
    }

    private final class RecordingProgressListener: ProgressListener {
        var progressCurrent: [UInt64] = []
        var progressTotal: [UInt64] = []

        func onCancelled() {}

        func onCompleted() {}

        func onError(errorMessage: String) {}

        func onProgress(current: UInt64, total: UInt64) {
            progressCurrent.append(current)
            progressTotal.append(total)
        }

        func onProgressWithSpeed(current: UInt64, total: UInt64, speedBytesPerSec: Double) {}

        func onStageChanged(stageName: String, stageDescription: String) {}
    }
}
