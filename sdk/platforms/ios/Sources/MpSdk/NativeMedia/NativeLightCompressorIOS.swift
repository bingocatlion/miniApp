import AVFoundation
import CoreGraphics
import Foundation

enum NativeLightCompressorQuality {
    case veryHigh
    case high
    case medium
    case low
    case veryLow
}

enum NativeLightCompressorResult {
    case onStart
    case onSuccess(Int, URL)
    case onFailure(Int, NativeLightCompressorError)
    case onCancelled
}

struct NativeLightCompressorError: LocalizedError {
    let title: String

    var errorDescription: String? {
        title
    }
}

final class NativeLightCompressorCancellation {
    private let lock = NSLock()
    private var cancelled = false
    private weak var videoReader: AVAssetReader?
    private weak var audioReader: AVAssetReader?
    private weak var videoWriter: AVAssetWriter?

    func attach(videoReader: AVAssetReader?, audioReader: AVAssetReader?, videoWriter: AVAssetWriter?) {
        lock.lock()
        self.videoReader = videoReader
        self.audioReader = audioReader
        self.videoWriter = videoWriter
        let shouldCancel = cancelled
        lock.unlock()
        if shouldCancel {
            videoReader?.cancelReading()
            audioReader?.cancelReading()
            videoWriter?.cancelWriting()
        }
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let videoReader = videoReader
        let audioReader = audioReader
        let videoWriter = videoWriter
        lock.unlock()
        videoReader?.cancelReading()
        audioReader?.cancelReading()
        videoWriter?.cancelWriting()
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
}

@available(iOS 14.0, tvOS 14.0, *)
struct NativeLightCompressorIOS {
    struct Video {
        struct Configuration {
            let quality: NativeLightCompressorQuality
            let isMinBitrateCheckEnabled: Bool
            let videoBitrateInMbps: Int?
            let disableAudio: Bool
            let keepOriginalResolution: Bool
            let videoSize: CGSize?

            init(
                quality: NativeLightCompressorQuality = .medium,
                isMinBitrateCheckEnabled: Bool = true,
                videoBitrateInMbps: Int? = nil,
                disableAudio: Bool = false,
                keepOriginalResolution: Bool = false,
                videoSize: CGSize? = nil
            ) {
                self.quality = quality
                self.isMinBitrateCheckEnabled = isMinBitrateCheckEnabled
                self.videoBitrateInMbps = videoBitrateInMbps
                self.disableAudio = disableAudio
                self.keepOriginalResolution = keepOriginalResolution
                self.videoSize = videoSize
            }
        }

        let source: URL
        let destination: URL
        let outputFileType: AVFileType
        let configuration: Configuration

        init(
            source: URL,
            destination: URL,
            outputFileType: AVFileType = .mov,
            configuration: Configuration = Configuration()
        ) {
            self.source = source
            self.destination = destination
            self.outputFileType = outputFileType
            self.configuration = configuration
        }
    }

    private let minBitrate = Float(2_000_000)
    private let minHeight = 640.0
    private let minWidth = 360.0

    func compressVideo(
        videos: [Video],
        cancellation: NativeLightCompressorCancellation,
        progressQueue: DispatchQueue = .main,
        progressHandler: ((Progress) -> Void)?,
        completion: @escaping (NativeLightCompressorResult) -> Void
    ) {
        guard !videos.isEmpty else {
            return
        }

        var frameCount: Int64 = 0

        for (index, video) in videos.enumerated() {
            if cancellation.isCancelled {
                completion(.onCancelled)
                continue
            }

            let source = video.source
            let destination = video.destination
            let configuration = video.configuration
            completion(.onStart)

            let videoAsset = AVURLAsset(url: source)
            guard let videoTrack = videoAsset.tracks(withMediaType: .video).first else {
                completion(.onFailure(index, NativeLightCompressorError(title: "Cannot find video track")))
                continue
            }

            let bitrate = videoTrack.estimatedDataRate
            if configuration.isMinBitrateCheckEnabled && bitrate <= minBitrate {
                completion(.onFailure(index, NativeLightCompressorError(title: "The provided bitrate is smaller than what is needed for compression try to set isMinBitRateEnabled to false")))
                continue
            }

            let newBitrate = configuration.videoBitrateInMbps == nil
                ? getBitrate(bitrate: bitrate, quality: configuration.quality)
                : configuration.videoBitrateInMbps! * 1_000_000

            let videoSize = videoTrack.naturalSize
            let size: (width: Int, height: Int) = configuration.videoSize == nil
                ? generateWidthAndHeight(
                    width: videoSize.width,
                    height: videoSize.height,
                    keepOriginalResolution: configuration.keepOriginalResolution
                )
                : fitWidthAndHeight(
                    width: videoSize.width,
                    height: videoSize.height,
                    maxWidth: configuration.videoSize!.width,
                    maxHeight: configuration.videoSize!.height
                )

            let durationInSeconds = videoAsset.duration.seconds
            let frameRate = videoTrack.nominalFrameRate
            let totalFrames = max(1, Int64(ceil(durationInSeconds * Double(frameRate))))
            let progress = Progress(totalUnitCount: totalFrames)

            let videoWriterInput = AVAssetWriterInput(
                mediaType: .video,
                outputSettings: getVideoWriterSettings(
                    bitrate: newBitrate,
                    width: size.width,
                    height: size.height
                )
            )
            videoWriterInput.expectsMediaDataInRealTime = true
            videoWriterInput.transform = videoTrack.preferredTransform

            guard let videoWriter = try? AVAssetWriter(outputURL: destination, fileType: video.outputFileType) else {
                completion(.onFailure(index, NativeLightCompressorError(title: "Cannot create AVAssetWriter")))
                continue
            }
            guard videoWriter.canAdd(videoWriterInput) else {
                completion(.onFailure(index, NativeLightCompressorError(title: "Cannot add video writer input")))
                continue
            }
            videoWriter.add(videoWriterInput)

            let videoReaderSettings: [String: AnyObject] = [
                kCVPixelBufferPixelFormatTypeKey as String: Int(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) as AnyObject,
            ]
            let videoReaderOutput = AVAssetReaderTrackOutput(track: videoTrack, outputSettings: videoReaderSettings)

            guard let videoReader = try? AVAssetReader(asset: videoAsset) else {
                completion(.onFailure(index, NativeLightCompressorError(title: "Cannot create AVAssetReader")))
                continue
            }
            guard videoReader.canAdd(videoReaderOutput) else {
                completion(.onFailure(index, NativeLightCompressorError(title: "Cannot add video reader output")))
                continue
            }
            videoReader.add(videoReaderOutput)

            let audioWriterInput = AVAssetWriterInput(mediaType: .audio, outputSettings: nil)
            audioWriterInput.expectsMediaDataInRealTime = false
            if videoWriter.canAdd(audioWriterInput) {
                videoWriter.add(audioWriterInput)
            }

            let audioPipeline: (reader: AVAssetReader, output: AVAssetReaderTrackOutput)?
            if let audioTrack = videoAsset.tracks(withMediaType: .audio).first {
                let output = AVAssetReaderTrackOutput(track: audioTrack, outputSettings: nil)
                let reader = try? AVAssetReader(asset: videoAsset)
                if reader?.canAdd(output) == true {
                    reader?.add(output)
                    audioPipeline = reader.map { ($0, output) }
                } else {
                    audioPipeline = nil
                }
            } else {
                audioPipeline = nil
            }

            cancellation.attach(videoReader: videoReader, audioReader: audioPipeline?.reader, videoWriter: videoWriter)

            guard videoWriter.startWriting(), videoReader.startReading() else {
                completion(.onFailure(index, NativeLightCompressorError(title: videoWriter.error?.localizedDescription ?? videoReader.error?.localizedDescription ?? "Cannot start compression")))
                continue
            }
            videoWriter.startSession(atSourceTime: .zero)

            let processingQueue = DispatchQueue(label: "mp.native.lightcompressor.ios.video.\(index)", qos: .background)
            var isFirstBuffer = true
            videoWriterInput.requestMediaDataWhenReady(on: processingQueue) {
                while videoWriterInput.isReadyForMoreMediaData {
                    if cancellation.isCancelled {
                        videoReader.cancelReading()
                        audioPipeline?.reader.cancelReading()
                        videoWriter.cancelWriting()
                        completion(.onCancelled)
                        return
                    }

                    frameCount += 1
                    if let progressHandler {
                        progress.completedUnitCount = min(frameCount, progress.totalUnitCount)
                        progressQueue.async {
                            progressHandler(progress)
                        }
                    }

                    let sampleBuffer = videoReaderOutput.copyNextSampleBuffer()
                    if videoReader.status == .reading, let sampleBuffer {
                        videoWriterInput.append(sampleBuffer)
                    } else {
                        videoWriterInput.markAsFinished()
                        if videoReader.status == .completed {
                            if let audioPipeline, !configuration.disableAudio {
                                let audioReader = audioPipeline.reader
                                let audioReaderOutput = audioPipeline.output
                                if audioReader.status != .reading || audioReader.status != .completed {
                                    audioReader.startReading()
                                    videoWriter.startSession(atSourceTime: .zero)
                                    let audioQueue = DispatchQueue(label: "mp.native.lightcompressor.ios.audio.\(index)", qos: .background)

                                    audioWriterInput.requestMediaDataWhenReady(on: audioQueue) {
                                        while audioWriterInput.isReadyForMoreMediaData {
                                            if cancellation.isCancelled {
                                                videoReader.cancelReading()
                                                audioReader.cancelReading()
                                                videoWriter.cancelWriting()
                                                completion(.onCancelled)
                                                return
                                            }

                                            let sampleBuffer = audioReaderOutput.copyNextSampleBuffer()
                                            if audioReader.status == .reading, let sampleBuffer {
                                                if isFirstBuffer {
                                                    let trim = CMTimeCopyAsDictionary(
                                                        CMTimeMake(value: 1024, timescale: 44_100),
                                                        allocator: kCFAllocatorDefault
                                                    )
                                                    CMSetAttachment(
                                                        sampleBuffer as CMAttachmentBearer,
                                                        key: kCMSampleBufferAttachmentKey_TrimDurationAtStart,
                                                        value: trim,
                                                        attachmentMode: kCMAttachmentMode_ShouldNotPropagate
                                                    )
                                                    isFirstBuffer = false
                                                }
                                                audioWriterInput.append(sampleBuffer)
                                            } else {
                                                audioWriterInput.markAsFinished()
                                                videoWriter.finishWriting {
                                                    completion(.onSuccess(index, destination))
                                                }
                                                return
                                            }
                                        }
                                    }
                                }
                            } else {
                                videoWriter.finishWriting {
                                    completion(.onSuccess(index, destination))
                                }
                            }
                        } else if videoReader.status == .failed {
                            completion(.onFailure(index, NativeLightCompressorError(title: videoReader.error?.localizedDescription ?? "Video reader failed")))
                        }
                        return
                    }
                }
            }
        }
    }

    private func getBitrate(bitrate: Float, quality: NativeLightCompressorQuality) -> Int {
        switch quality {
        case .veryHigh:
            return Int(bitrate * 0.6)
        case .high:
            return Int(bitrate * 0.4)
        case .medium:
            return Int(bitrate * 0.3)
        case .low:
            return Int(bitrate * 0.2)
        case .veryLow:
            return Int(bitrate * 0.1)
        }
    }

    private func generateWidthAndHeight(
        width: CGFloat,
        height: CGFloat,
        keepOriginalResolution: Bool
    ) -> (width: Int, height: Int) {
        if keepOriginalResolution {
            return (Int(width), Int(height))
        }

        let newWidth: Int
        let newHeight: Int

        if width >= 1920 || height >= 1920 {
            newWidth = Int(width * 0.5 / 16) * 16
            newHeight = Int(height * 0.5 / 16) * 16
        } else if width >= 1280 || height >= 1280 {
            newWidth = Int(width * 0.75 / 16) * 16
            newHeight = Int(height * 0.75 / 16) * 16
        } else if width >= 960 || height >= 960 {
            if width > height {
                newWidth = Int(minHeight * 0.95 / 16) * 16
                newHeight = Int(minWidth * 0.95 / 16) * 16
            } else {
                newWidth = Int(minWidth * 0.95 / 16) * 16
                newHeight = Int(minHeight * 0.95 / 16) * 16
            }
        } else {
            newWidth = Int(width * 0.9 / 16) * 16
            newHeight = Int(height * 0.9 / 16) * 16
        }

        return (newWidth, newHeight)
    }

    private func fitWidthAndHeight(
        width: CGFloat,
        height: CGFloat,
        maxWidth: CGFloat,
        maxHeight: CGFloat
    ) -> (width: Int, height: Int) {
        guard width > 0, height > 0, maxWidth > 0, maxHeight > 0 else {
            return (Int(width), Int(height))
        }
        let scale = min(1.0, maxWidth / width, maxHeight / height)
        let fittedWidth = Int(width * scale / 2) * 2
        let fittedHeight = Int(height * scale / 2) * 2
        return (max(2, fittedWidth), max(2, fittedHeight))
    }

    private func getVideoWriterSettings(bitrate: Int, width: Int, height: Int) -> [String: AnyObject] {
        let videoWriterCompressionSettings = [
            AVVideoAverageBitRateKey: bitrate,
        ]

        return [
            AVVideoCodecKey: AVVideoCodecType.h264 as AnyObject,
            AVVideoCompressionPropertiesKey: videoWriterCompressionSettings as AnyObject,
            AVVideoWidthKey: width as AnyObject,
            AVVideoHeightKey: height as AnyObject,
        ]
    }
}
