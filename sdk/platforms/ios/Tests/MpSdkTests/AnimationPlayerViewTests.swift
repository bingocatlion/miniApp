import XCTest
#if canImport(UIKit)
import UIKit
@testable import MpSdk

final class AnimationPlayerViewTests: XCTestCase {
    func testAnimationPlayerViewKeepsFixedCanvasAndComposesExternalFrameObserver() throws {
        let controller = MpAnimationPlayerController(animationManager: AnimationManager())
        let view = MpAnimationPlayerView(playerController: controller)
        var observedFrames = 0

        XCTAssertEqual(view.contentMode, .scaleAspectFit)
        XCTAssertTrue(view.clipsToBounds)
        XCTAssertEqual(view.intrinsicContentSize, .zero)

        controller.onFrame = { _, _ in
            observedFrames += 1
        }

        let data = try demoData(named: "20", extension: "tgs")
        let metadata = try view.load(data: data, cacheKeyHint: "ios-unit-20.tgs")

        XCTAssertGreaterThan(metadata.frameCount, 0)
        XCTAssertGreaterThan(observedFrames, 0)
        XCTAssertNotNil(view.image)
    }

    func testWebmEmojiPlayerViewKeepsFixedCanvasAndComposesExternalFrameObserver() throws {
        let controller = MpWebmEmojiPlayerController()
        let view = MpWebmEmojiPlayerView(playerController: controller)
        var observedFrames = 0

        XCTAssertEqual(view.contentMode, .scaleAspectFit)
        XCTAssertTrue(view.clipsToBounds)
        XCTAssertEqual(view.intrinsicContentSize, .zero)

        controller.onFrame = { _, _ in
            observedFrames += 1
        }

        let frameUrl = try makeRgbaFrame(width: 2, height: 2)
        let manifest = """
        {
          "file_id": "ios-unit-webm",
          "source_file_id": "ios-unit-webm-source",
          "format": "rgba8_unpremultiplied",
          "frame_duration_ms": 33,
          "frames": [
            {
              "path": "\(frameUrl.path)",
              "format": "rgba8_unpremultiplied",
              "width": 2,
              "height": 2,
              "byte_count": 16
            }
          ]
        }
        """

        let sequence = try view.loadFrameSequence(manifestJson: manifest)

        XCTAssertEqual(sequence.frames.count, 1)
        XCTAssertTrue(controller.isFrameSequenceLoaded)
        XCTAssertGreaterThan(observedFrames, 0)
        XCTAssertNotNil(view.image)
    }

    private func demoData(named name: String, extension ext: String) throws -> Data {
        let candidateRoots = [
            URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .appendingPathComponent("demos"),
            URL(fileURLWithPath: "/Volumes/KIOXIA/Mp/demos"),
        ]
        for root in candidateRoots {
            let url = root.appendingPathComponent("\(name).\(ext)")
            if FileManager.default.fileExists(atPath: url.path) {
                return try Data(contentsOf: url)
            }
        }
        throw XCTSkip("demo asset \(name).\(ext) is unavailable")
    }

    private func makeRgbaFrame(width: Int, height: Int) throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("mp-ios-webm-frame-\(UUID().uuidString).rgba")
        let pixel: [UInt8] = [255, 0, 0, 255]
        let bytes = Array(repeating: pixel, count: width * height).flatMap { $0 }
        try Data(bytes).write(to: url)
        return url
    }
}
#endif
