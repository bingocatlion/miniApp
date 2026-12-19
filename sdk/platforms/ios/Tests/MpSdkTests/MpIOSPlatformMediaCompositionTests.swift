import AVFoundation
import CoreVideo
import ImageIO
import XCTest
import zlib
@testable import MpSdk

final class MpIOSPlatformMediaCompositionTests: XCTestCase {
    /// Reads an exported clip to check source time, output dimensions and the fitted canvas.
    func testTrimsTheRequestedSourceTimeIntoAnExactCanvas() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let destination = folder.appendingPathComponent("composition.mp4")
        try makeSource(at: source)
        let timeline: [String: Any] = [
            "duration_ms": 500,
            "canvas": ["width": 320, "height": 240],
            "tracks": [[
                "id": "base", "kind": "video", "transform": [String: Any](),
                "source": ["local_path": source.path],
                "time": ["start_ms": 0, "duration_ms": 500, "source_start_ms": 1250],
            ]],
        ]
        let configuration = try encode([
            "op": "compose", "timeline": timeline,
            "output": ["container": "mp4", "resolution": ["width": 320, "height": 240]],
            "options": ["app_session": true],
        ])
        let receipt = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-trim", "output_local_path": destination.path, "request_json": configuration,
        ]))
        let result = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(receipt.utf8)) as? [String: Any])
        XCTAssertEqual(result["output_local_path"] as? String, destination.path)

        let asset = AVURLAsset(url: destination)
        let track = try XCTUnwrap(asset.tracks(withMediaType: .video).first)
        let format = try XCTUnwrap((track.formatDescriptions as? [CMFormatDescription])?.first)
        XCTAssertEqual(CMFormatDescriptionGetMediaSubType(format), kCMVideoCodecType_H264)
        let dimensions = CMVideoFormatDescriptionGetDimensions(format)
        XCTAssertEqual(dimensions.width, 320)
        XCTAssertEqual(dimensions.height, 240)
        XCTAssertEqual(CMTimeGetSeconds(asset.duration), 0.5, accuracy: 0.034)

        let generator = AVAssetImageGenerator(asset: asset)
        let frame = try generator.copyCGImage(at: CMTime(value: 1, timescale: 4), actualTime: nil)
        XCTAssertGreaterThan(try brightness(frame, x: 160, y: 120), 200)
        XCTAssertLessThan(try brightness(frame, x: 160, y: 8), 30)
    }

    /// Reports visual and audio tracks for the application timeline renderer.
    func testProbeReportsApplicationImageTracks() throws {
        let probe = try MpIOSPlatformMediaCompositionProcessor().probeCompositionCapabilitiesJson()
        let capabilities = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(probe.utf8)) as? [String: Any])
        let app = try XCTUnwrap(capabilities["app_session"] as? [String: Any])
        XCTAssertEqual(app["tracks"] as? [String], ["video", "audio", "image", "tgs", "webm"])
        XCTAssertEqual(app["webm_frame_source"] as? String, "sdk_png_v1")
        XCTAssertEqual(app["image_keyframe_interpolation"] as? [String], ["linear", "hold"])
        XCTAssertEqual(capabilities["tracks"] as? [String], ["video"])
    }

    /// Samples exact video frames to check image timing, placement, opacity and explicit stacking order.
    func testComposesTimedImageLayersInZOrder() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let red = folder.appendingPathComponent("red.png")
        let blue = folder.appendingPathComponent("blue.png")
        let destination = folder.appendingPathComponent("images.mp4")
        try makeSource(at: source)
        try makeImage(at: red, red: 1, green: 0, blue: 0, withTopStripe: true)
        try makeImage(at: blue, red: 0, green: 0, blue: 1)
        let tracks: [[String: Any]] = [
            imageTrack(id: "front", source: blue, startMs: 400, durationMs: 200, size: 0.18, opacity: 0.5, order: 9),
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            imageTrack(id: "back", source: red, startMs: 200, durationMs: 600, size: 0.32, opacity: 1, order: 2),
        ]
        let output = try encode([
            "options": ["app_session": true],
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "fps": 30],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-images", "output_local_path": destination.path, "request_json": output,
        ]))
        let generator = exactFrames(in: destination)
        func sample(_ ms: Int64, x: Int = 96, y: Int = 72) throws -> [UInt8] {
            try sampleColor(ms, x: x, y: y, from: generator)
        }
        XCTAssertLessThan(try XCTUnwrap(sample(100).max()), 35)
        XCTAssertGreaterThan(try sample(300)[0], 200)
        XCTAssertGreaterThan(try sample(300, y: 43)[1], 90)
        XCTAssertLessThan(try sample(300, y: 43)[1], 170)
        XCTAssertGreaterThan(try sample(300, y: 101)[0], 200)
        let combined = try sample(500)
        XCTAssertGreaterThan(combined[0], 75)
        XCTAssertGreaterThan(combined[2], 75)
        XCTAssertLessThan(combined[1], 35)
        XCTAssertGreaterThan(try sample(500, x: 135)[0], 200)
        XCTAssertLessThan(try XCTUnwrap(sample(500, y: 168).max()), 35)
        XCTAssertGreaterThan(try sample(700)[0], 200)
        XCTAssertLessThan(try sample(700)[2], 35)
        XCTAssertLessThan(try XCTUnwrap(sample(900).max()), 35)
    }

    /// Verifies linear movement and opacity, followed by a hold and a rotated, scaled final image.
    func testComposesImageKeyframesOnTheTrackClock() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let red = folder.appendingPathComponent("red.png")
        let destination = folder.appendingPathComponent("keyframes.mp4")
        try makeSource(at: source)
        try makeImage(at: red, red: 1, green: 0, blue: 0)
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            ["id": "animated", "kind": "image", "source": ["local_path": red.path],
             "time": ["start_ms": 200, "duration_ms": 650],
             "transform": ["center": ["x": 0.2, "y": 0.3], "size": ["width": 0.2, "height": 0.1]],
             "keyframes": [
                ["at_ms": 0, "opacity": 0.2],
                ["time_ms": 200, "center": ["x": 0.5, "y": 0.3], "interpolation": "hold"],
                ["at_ms": 400, "center": ["x": 0.8, "y": 0.3], "rotation_deg": 90, "scale": 1.5],
             ]],
        ]
        let output = try encode([
            "options": ["app_session": true],
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "fps": 30],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-image-keyframes", "output_local_path": destination.path, "request_json": output,
        ]))
        let generator = exactFrames(in: destination)
        func redChannel(_ ms: Int64, x: Int, y: Int = 72) throws -> UInt8 {
            try sampleColor(ms, x: x, y: y, from: generator)[0]
        }
        let moving = try redChannel(300, x: 112)
        XCTAssertGreaterThan(moving, 110)
        XCTAssertLessThan(moving, 195)
        XCTAssertLessThan(try redChannel(300, x: 160), 35)
        XCTAssertGreaterThan(try redChannel(500, x: 160), 200)
        XCTAssertLessThan(try redChannel(500, x: 208), 35)
        XCTAssertGreaterThan(try redChannel(700, x: 256, y: 112), 200)
        XCTAssertLessThan(try redChannel(700, x: 280), 35)
        XCTAssertLessThan(try redChannel(700, x: 160), 35)
        XCTAssertLessThan(try redChannel(900, x: 256), 35)
    }

    /// Checks real TGS colors at exact output times, including source trim, looping and transparency.
    func testComposesTgsFramesWithTrimAndLoop() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let sticker = folder.appendingPathComponent("overlay.tgs")
        let destination = folder.appendingPathComponent("tgs.mp4")
        try makeSource(at: source)
        try makeTgs(at: sticker)
        var loopTrack = tgsTrack(id: "repeat", source: sticker, centerX: 0.68, loop: true)
        loopTrack["keyframes"] = [
            ["at_ms": 150, "center": ["x": 0.68, "y": 0.3]],
            ["at_ms": 250, "center": ["x": 0.84, "y": 0.3]],
        ]
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            tgsTrack(id: "once", source: sticker, centerX: 0.3, loop: false),
            loopTrack,
        ]
        let request = try encode([
            "options": ["app_session": true],
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "fps": 30],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-tgs", "output_local_path": destination.path, "request_json": request,
        ]))

        let generator = exactFrames(in: destination)
        func sample(_ ms: Int64, x: Int = 96, y: Int = 55) throws -> [UInt8] {
            try sampleColor(ms, x: x, y: y, from: generator)
        }
        XCTAssertLessThan(try XCTUnwrap(sample(100).max()), 35)
        XCTAssertGreaterThan(try sample(300)[1], 185)
        XCTAssertGreaterThan(try sample(300, x: 218)[1], 185)
        XCTAssertLessThan(try XCTUnwrap(sample(300, y: 89).max()), 35)
        XCTAssertLessThan(try XCTUnwrap(sample(300, x: 58).max()), 35)
        XCTAssertLessThan(try XCTUnwrap(sample(400).max()), 35)
        XCTAssertGreaterThan(try sample(400, x: 218)[0], 195)
        XCTAssertGreaterThan(try sample(500, x: 269)[1], 185)
        XCTAssertLessThan(try XCTUnwrap(sample(500, x: 218).max()), 35)
        XCTAssertLessThan(try XCTUnwrap(sample(600, x: 269).max()), 35)
    }

    /// Reads mixed-rate WebM frames at their supplied timestamps after trim and loop.
    func testComposesPreparedWebmUsingItsVariablePresentationTimes() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let overlay = folder.appendingPathComponent("staged.webm")
        let destination = folder.appendingPathComponent("webm.mp4")
        try makeSource(at: source)
        try Data([0x1a, 0x45, 0xdf, 0xa3]).write(to: overlay)
        var stagedFrames: [[String: Any]] = []
        for (index, atUs) in [0, 70_000, 185_000].enumerated() {
            let frame = folder.appendingPathComponent("frame-\(index).png")
            try makeImage(at: frame, red: index == 0 ? 1 : 0, green: index == 1 ? 1 : 0,
                          blue: index == 2 ? 1 : 0, withTopStripe: index == 1)
            stagedFrames.append(["at_us": atUs, "local_path": frame.path])
        }
        func webmTrack(_ id: String, x: Double, loops: Bool) -> [String: Any] {
            [
                "id": id, "kind": "webm",
                "source": ["local_path": overlay.path,
                           "webm_frames": ["duration_us": 217_000, "frames": stagedFrames]],
                "time": ["start_ms": 200, "duration_ms": 500, "source_start_ms": 40],
                "render": ["loop": loops, "background": "transparent"],
                "transform": ["center": ["x": x, "y": 0.5], "size": ["width": 0.32, "height": 0.32]],
            ]
        }
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            webmTrack("once", x: 0.3, loops: false),
            webmTrack("loop", x: 0.7, loops: true),
        ]
        let request = try encode([
            "options": ["app_session": true],
            "timeline": ["duration_ms": 1_000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "fps": 30],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-webm", "output_local_path": destination.path, "request_json": request,
        ]))

        let generator = exactFrames(in: destination)
        func sample(_ time: Int64, x: Int = 96, y: Int = 120) throws -> [UInt8] {
            try sampleColor(time, x: x, y: y, from: generator)
        }
        XCTAssertLessThan(try XCTUnwrap(sample(100).max()), 35)
        XCTAssertGreaterThan(try sample(200)[0], 185)
        XCTAssertGreaterThan(try sample(300)[1], 185)
        XCTAssertTrue((65 ... 165).contains(try sample(300, y: 90)[1]))
        XCTAssertGreaterThan(try sample(367)[2], 185)
        XCTAssertLessThan(try XCTUnwrap(sample(400).max()), 35)
        XCTAssertGreaterThan(try sample(400, x: 224)[0], 185)
        XCTAssertGreaterThan(try sample(500, x: 224)[1], 185)
        XCTAssertLessThan(try XCTUnwrap(sample(733, x: 224).max()), 35)
    }

    /// Uses the stable media error and leaves no draft when a staged TGS is malformed.
    func testRejectsMalformedTgsWithoutPublishing() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let sticker = folder.appendingPathComponent("invalid.tgs")
        let destination = folder.appendingPathComponent("invalid.mp4")
        try makeSource(at: source)
        try Data("not a gzip sticker".utf8).write(to: sticker)
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            tgsTrack(id: "invalid", source: sticker, centerX: 0.3, loop: false),
        ]
        let request = try encode([
            "options": ["app_session": true],
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240]],
        ])
        let envelope = try encode(["task_id": "invalid-tgs", "output_local_path": destination.path, "request_json": request])
        XCTAssertThrowsError(try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: envelope)) { error in
            guard case let SdkError.FileOperationError(failure) = error else {
                return XCTFail("Unexpected error: \(error)")
            }
            XCTAssertEqual(failure.code, 9016)
        }
        XCTAssertEqual(Set(try Foundation.FileManager.default.contentsOfDirectory(atPath: folder.path)),
                       Set([source.lastPathComponent, sticker.lastPathComponent]))
    }

    /// Makes a TGS layer with a nonzero asset offset and an independent track clock.
    private func tgsTrack(id: String, source: URL, centerX: Double, loop: Bool) -> [String: Any] {
        ["id": id, "kind": "tgs", "source": ["local_path": source.path],
         "time": ["start_ms": 250, "duration_ms": 310, "source_start_ms": 110],
         "transform": ["center": ["x": centerX, "y": 0.3], "size": ["width": 0.28, "height": 0.28]],
         "render": ["loop": loop, "background": "transparent"]]
    }

    /// Writes a gzip-packed original Lottie with colored shapes in separate source intervals.
    private func makeTgs(at url: URL) throws {
        func layer(index: Int, start: Int, end: Int, rgb: String) -> String {
            """
            {"ddd":0,"ind":\(index),"ty":4,"nm":"marker","sr":1,"ip":\(start),"op":\(end),"st":0,"bm":0,
             "ks":{"o":{"a":0,"k":100},"r":{"a":0,"k":0},"p":{"a":0,"k":[0,0,0]},
                   "a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}},
             "shapes":[{"ty":"el","d":1,"p":{"a":0,"k":[256,128]},"s":{"a":0,"k":[320,160]}},
                       {"ty":"fl","c":{"a":0,"k":[\(rgb),1]},"o":{"a":0,"k":100},"r":1}]}
            """
        }
        let json = """
        {"v":"5.7.0","tgs":1,"fr":60,"ip":0,"op":12,"w":512,"h":512,"assets":[],
         "layers":[\(layer(index: 1, start: 0, end: 6, rgb: "1,0,0")),\(layer(index: 2, start: 6, end: 12, rgb: "0,1,0"))]}
        """
        let data = Data(json.utf8)
        let gzip = try XCTUnwrap(gzopen(url.path, "wb"))
        let count = data.withUnsafeBytes { gzwrite(gzip, $0.baseAddress, UInt32($0.count)) }
        let result = gzclose(gzip)
        XCTAssertEqual(Int(count), data.count)
        XCTAssertEqual(result, Z_OK)
    }

    /// Configures the reader to decode the specified output frame without a tolerance window.
    private func exactFrames(in url: URL) -> AVAssetImageGenerator {
        let generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero
        return generator
    }

    /// Decodes the requested output frame and samples one pixel.
    private func sampleColor(_ ms: Int64, x: Int, y: Int, from generator: AVAssetImageGenerator) throws -> [UInt8] {
        let image = try generator.copyCGImage(at: CMTime(value: ms, timescale: 1_000), actualTime: nil)
        return try color(image, x: x, y: y)
    }

    /// Describes a static image using the same normalized coordinates as the application timeline.
    private func imageTrack(
        id: String, source: URL, startMs: Int, durationMs: Int, size: Double, opacity: Double, order: Int
    ) -> [String: Any] {
        ["id": id, "kind": "image", "source": ["local_path": source.path],
         "time": ["start_ms": startMs, "duration_ms": durationMs],
         "transform": ["center": ["x": 0.3, "y": 0.3], "size": ["width": size, "height": size],
                       "opacity": opacity, "z_index": order]]
    }

    /// Generates an original RGBA PNG fixture without external assets or services.
    private func makeImage(
        at path: URL, red: CGFloat, green: CGFloat, blue: CGFloat, withTopStripe: Bool = false
    ) throws {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: 32, height: 32, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(red: red, green: green, blue: blue, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 32, height: 32))
        if withTopStripe {
            context.setBlendMode(.copy)
            context.setFillColor(red: 0, green: 1, blue: 0, alpha: 0.5)
            context.fill(CGRect(x: 0, y: 24, width: 32, height: 8))
        }
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(path as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()), nil)
        guard CGImageDestinationFinalize(destination) else { throw FixtureError.encoding }
    }

    /// Decodes the AAC result to verify an external sound starts and ends at its timeline position.
    func testReplacesAudioWithAnOffsetAndTrimmedSource() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let tone = folder.appendingPathComponent("tone.caf")
        let destination = folder.appendingPathComponent("composition.mp4")
        try makeSource(at: source)
        try makeTone(at: tone)
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            ["id": "tone", "kind": "audio", "source": ["local_path": tone.path],
             "time": ["start_ms": 350, "duration_ms": 400, "source_start_ms": 600],
             "mix": ["volume": 0.5, "fade_in_ms": 40, "fade_out_ms": 40]],
        ]
        let configuration = try encode([
            "op": "compose", "options": ["app_session": true],
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["container": "mp4", "resolution": ["width": 320, "height": 240],
                       "audio_codec": "aac", "audio_mix_policy": "replace"],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-audio", "output_local_path": destination.path, "request_json": configuration,
        ]))

        let asset = AVURLAsset(url: destination)
        let track = try XCTUnwrap(asset.tracks(withMediaType: .audio).first)
        let format = try XCTUnwrap((track.formatDescriptions as? [CMFormatDescription])?.first)
        XCTAssertEqual(CMFormatDescriptionGetMediaSubType(format), kAudioFormatMPEG4AAC)
        let peaks = try audioPeaks(asset, track: track)
        let peak = peaks.filter { 0.45...0.65 ~= $0.time }.map(\.value).max() ?? 0
        XCTAssertGreaterThan(peak, 2300)
        XCTAssertLessThan(peak, 4200)
        XCTAssertLessThan(peaks.filter { $0.time < 0.30 || $0.time > 0.80 }.map(\.value).max() ?? 0, 500)
    }

    /// Checks that overlapping timeline audio is mixed into one AAC track.
    func testMixesOverlappingAudioTracks() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let tone = folder.appendingPathComponent("tone.caf")
        let destination = folder.appendingPathComponent("composition.mp4")
        try makeSource(at: source)
        try makeTone(at: tone)
        let tracks: [[String: Any]] = [
            ["id": "base", "kind": "video", "source": ["local_path": source.path]],
            ["id": "first", "kind": "audio", "source": ["local_path": tone.path],
             "time": ["start_ms": 200, "duration_ms": 650, "source_start_ms": 500], "mix": ["volume": 0.5]],
            ["id": "second", "kind": "audio", "source": ["local_path": tone.path],
             "time": ["start_ms": 450, "duration_ms": 350, "source_start_ms": 600], "mix": ["volume": 0.5]],
        ]
        let configuration = try encode([
            "timeline": ["duration_ms": 1000, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "audio_mix_policy": "mix"],
            "options": ["app_session": true],
        ])
        _ = try MpIOSPlatformMediaCompositionProcessor().composeMediaJson(requestJson: encode([
            "task_id": "test-mix", "output_local_path": destination.path, "request_json": configuration,
        ]))
        let asset = AVURLAsset(url: destination)
        let audio = asset.tracks(withMediaType: .audio)
        XCTAssertEqual(audio.count, 1)
        let peaks = try audioPeaks(asset, track: XCTUnwrap(audio.first))
        let solo = peaks.filter { 0.28...0.38 ~= $0.time }.map(\.value).max() ?? 0
        let overlap = peaks.filter { 0.55...0.68 ~= $0.time }.map(\.value).max() ?? 0
        XCTAssertGreaterThan(solo, 2300)
        XCTAssertLessThan(solo, 4200)
        XCTAssertGreaterThan(overlap, 4500)
        XCTAssertLessThan(overlap, 7600)
    }

    /// Verifies output frame cadence and the correct letterbox direction after baking rotation.
    func testBakesSourceRotationAndHonorsFrameRate() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let png = folder.appendingPathComponent("red.png")
        try makeSource(at: source, rotation: CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: 360, ty: 0))
        try makeImage(at: png, red: 1, green: 0, blue: 0)
        let base: [String: Any] = [
            "id": "base", "kind": "video", "source": ["local_path": source.path],
            "time": ["duration_ms": 500, "source_start_ms": 1250],
        ]
        let overlay = imageTrack(id: "overlay", source: png, startMs: 0, durationMs: 500, size: 0.08,
                                 opacity: 1, order: 0)
        let processor = MpIOSPlatformMediaCompositionProcessor()
        for (index, tracks) in [[base], [base, overlay]].enumerated() {
            let destination = folder.appendingPathComponent("composition-\(index).mp4")
            try verifyRotatedExport(tracks: tracks, at: destination, processor: processor)
            if tracks.count == 2 {
                let red = try sampleColor(250, x: 96, y: 72, from: exactFrames(in: destination))
                XCTAssertGreaterThan(red[0], 200)
                XCTAssertLessThan(red[1], 35)
            }
        }
    }

    /// Verifies orientation, centered letterboxing and the frame rate of either compositor.
    private func verifyRotatedExport(
        tracks: [[String: Any]], at destination: URL, processor: MpIOSPlatformMediaCompositionProcessor
    ) throws {
        let configuration = try encode([
            "timeline": ["duration_ms": 500, "canvas": ["width": 320, "height": 240], "tracks": tracks],
            "output": ["resolution": ["width": 320, "height": 240], "fps": 24],
            "options": ["app_session": true],
        ])
        _ = try processor.composeMediaJson(requestJson: encode([
            "task_id": "test-rotate", "output_local_path": destination.path, "request_json": configuration,
        ]))
        let asset = AVURLAsset(url: destination)
        let video = try XCTUnwrap(asset.tracks(withMediaType: .video).first)
        XCTAssertTrue(video.preferredTransform.isIdentity)
        XCTAssertEqual(video.nominalFrameRate, 24, accuracy: 0.1)
        let image = try AVAssetImageGenerator(asset: asset).copyCGImage(at: CMTime(value: 1, timescale: 4),
                                                                        actualTime: nil)
        XCTAssertGreaterThan(try brightness(image, x: 160, y: 10), 200)
        XCTAssertLessThan(try brightness(image, x: 10, y: 120), 30)
    }

    /// Forces an export deadline and checks that the processor discards its draft before returning.
    func testTimedOutExportRemovesUnpublishedDraft() throws {
        let folder = try workspace()
        let source = folder.appendingPathComponent("source.mp4")
        let destination = folder.appendingPathComponent("composition.mp4")
        try makeSource(at: source)
        let tracks = [["id": "base", "kind": "video", "source": ["local_path": source.path]]] as [[String: Any]]
        let configuration = try encode([
            "timeline": ["duration_ms": 1000, "canvas": ["width": 640, "height": 360], "tracks": tracks],
            "output": ["resolution": ["width": 640, "height": 360]], "options": ["app_session": true],
        ])
        let processor = MpIOSPlatformMediaCompositionProcessor(timeoutSeconds: 0)
        let envelope = try encode([
            "task_id": "test-timeout", "output_local_path": destination.path, "request_json": configuration,
        ])
        XCTAssertThrowsError(try processor.composeMediaJson(requestJson: envelope)) { error in
            guard case MpIOSPlatformMediaCompositionProcessorError.nativeCompositionFailed("export timed out") = error
            else { return XCTFail("Unexpected error: \(error)") }
        }
        XCTAssertFalse(try processor.cancelCompositionTask(taskId: "test-timeout"))
        let files = try Foundation.FileManager.default.contentsOfDirectory(atPath: folder.path)
        XCTAssertEqual(files, [source.lastPathComponent])
    }

    /// Gives each export its own temporary directory and removes it after the test settles.
    private func workspace() throws -> URL {
        let files = Foundation.FileManager.default
        let folder = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        addTeardownBlock { try files.removeItem(at: folder) }
        return folder
    }

    /// Encodes one second of dark frames followed by one second of bright frames.
    private func makeSource(at url: URL, rotation: CGAffineTransform = .identity) throws {
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: 640, AVVideoHeightKey: 360,
        ])
        let pixels = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 640, kCVPixelBufferHeightKey as String: 360,
        ])
        input.transform = rotation
        writer.add(input)
        guard writer.startWriting() else { throw writer.error ?? FixtureError.encoding }
        writer.startSession(atSourceTime: .zero)
        let pool = try XCTUnwrap(pixels.pixelBufferPool)
        let deadline = Date().addingTimeInterval(10)
        for frame in 0..<60 {
            while !input.isReadyForMoreMediaData && writer.status == .writing && Date() < deadline {
                Thread.sleep(forTimeInterval: 0.001)
            }
            guard input.isReadyForMoreMediaData else { throw writer.error ?? FixtureError.encoding }
            var pixelBuffer: CVPixelBuffer?
            guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &pixelBuffer) == kCVReturnSuccess else {
                throw FixtureError.encoding
            }
            let buffer = try XCTUnwrap(pixelBuffer)
            CVPixelBufferLockBaseAddress(buffer, [])
            memset(CVPixelBufferGetBaseAddress(buffer), frame < 30 ? 16 : 240, CVPixelBufferGetDataSize(buffer))
            CVPixelBufferUnlockBaseAddress(buffer, [])
            guard pixels.append(buffer, withPresentationTime: CMTime(value: Int64(frame), timescale: 30)) else {
                throw writer.error ?? FixtureError.encoding
            }
        }
        input.markAsFinished()
        let done = DispatchSemaphore(value: 0)
        writer.finishWriting { done.signal() }
        guard done.wait(timeout: .now() + 10) == .success, writer.status == .completed else {
            throw writer.error ?? FixtureError.encoding
        }
    }

    /// Makes a PCM clip whose first half is silent and whose second half contains a tone.
    private func makeTone(at url: URL) throws {
        let format = try XCTUnwrap(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000,
                                                 channels: 1, interleaved: true))
        let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 57_600))
        buffer.frameLength = buffer.frameCapacity
        let samples = try XCTUnwrap(buffer.int16ChannelData?[0])
        for frame in 0..<Int(buffer.frameLength) {
            samples[frame] = frame < 24_000 ? 0 : Int16(6000 * sin(2 * .pi * 440 * Double(frame) / 48_000))
        }
        let file = try AVAudioFile(forWriting: url, settings: format.settings,
                                   commonFormat: .pcmFormatInt16, interleaved: true)
        try file.write(from: buffer)
    }

    /// Measures PCM frames at their presentation times even when the decoder groups them in large blocks.
    private func audioPeaks(_ asset: AVAsset, track: AVAssetTrack) throws -> [(time: Double, value: Int)] {
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM,
            AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsBigEndianKey: false,
            AVLinearPCMIsFloatKey: false,
            AVLinearPCMIsNonInterleaved: false,
        ])
        reader.add(output)
        guard reader.startReading() else { throw reader.error ?? FixtureError.encoding }
        var peaks: [(Double, Int)] = []
        while let sample = output.copyNextSampleBuffer() {
            let data = try XCTUnwrap(CMSampleBufferGetDataBuffer(sample))
            let format = try XCTUnwrap(CMSampleBufferGetFormatDescription(sample))
            let audio = try XCTUnwrap(CMAudioFormatDescriptionGetStreamBasicDescription(format)).pointee
            let channels = Int(audio.mChannelsPerFrame)
            let frames = CMSampleBufferGetNumSamples(sample)
            let bytes = CMBlockBufferGetDataLength(data)
            guard frames > 0, channels > 0, audio.mSampleRate > 0,
                  bytes == frames * channels * MemoryLayout<Int16>.size else { throw FixtureError.encoding }
            var pcm = [Int16](repeating: 0, count: bytes / MemoryLayout<Int16>.size)
            let copied = pcm.withUnsafeMutableBytes { buffer in
                CMBlockBufferCopyDataBytes(data, atOffset: 0, dataLength: bytes, destination: buffer.baseAddress!)
            }
            guard copied == kCMBlockBufferNoErr else { throw FixtureError.encoding }
            let start = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample))
            for frame in 0..<frames {
                let index = frame * channels
                let peak = pcm[index..<(index + channels)].map { abs(Int($0)) }.max() ?? 0
                peaks.append((start + Double(frame) / audio.mSampleRate, peak))
            }
        }
        guard reader.status == .completed else { throw reader.error ?? FixtureError.encoding }
        return peaks
    }

    /// Samples one decoded pixel in device gray so the assertion is independent of bitmap layout.
    private func brightness(_ image: CGImage, x: Int, y: Int) throws -> UInt8 {
        let pixel = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1)))
        var value: UInt8 = 0
        try withUnsafeMutablePointer(to: &value) { pointer in
            let context = try XCTUnwrap(CGContext(
                data: pointer, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 1,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            ))
            context.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        }
        return value
    }

    /// Samples one encoded frame pixel in RGB independent of the decoder's pixel representation.
    private func color(_ image: CGImage, x: Int, y: Int) throws -> [UInt8] {
        let pixel = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1)))
        var rgba = [UInt8](repeating: 0, count: 4)
        try rgba.withUnsafeMutableBytes { bytes in
            let context = try XCTUnwrap(CGContext(
                data: bytes.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        }
        return Array(rgba.prefix(3))
    }

    /// Generates the same nested JSON envelope the native bridge sends.
    private func encode(_ value: [String: Any]) throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
    }

    private enum FixtureError: Error { case encoding }
}
