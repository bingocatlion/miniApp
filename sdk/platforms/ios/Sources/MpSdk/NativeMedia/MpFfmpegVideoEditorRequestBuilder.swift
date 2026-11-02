import Foundation

public enum MpFfmpegVideoEditorRequestBuilder {
    public struct Capabilities: Equatable {
        public let linked: Bool
        public let hasH264Encoder: Bool
        public let hasLibx264Encoder: Bool
        public let hasH264VideoToolboxEncoder: Bool
        public let hasLibvpxVp9Encoder: Bool

        public init(
            linked: Bool,
            hasH264Encoder: Bool,
            hasLibx264Encoder: Bool,
            hasH264VideoToolboxEncoder: Bool,
            hasLibvpxVp9Encoder: Bool
        ) {
            self.linked = linked
            self.hasH264Encoder = hasH264Encoder
            self.hasLibx264Encoder = hasLibx264Encoder
            self.hasH264VideoToolboxEncoder = hasH264VideoToolboxEncoder
            self.hasLibvpxVp9Encoder = hasLibvpxVp9Encoder
        }

        public static func fromProbeJson(_ json: String) throws -> Capabilities {
            guard let data = json.data(using: .utf8),
                  let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NSError(domain: "MpFfmpegVideoEditorRequestBuilder", code: 1, userInfo: [
                    NSLocalizedDescriptionKey: "invalid FFmpeg probe JSON",
                ])
            }
            return Capabilities(
                linked: object["linked"] as? Bool ?? false,
                hasH264Encoder: object["has_h264_encoder"] as? Bool ?? false,
                hasLibx264Encoder: object["has_libx264_encoder"] as? Bool ?? false,
                hasH264VideoToolboxEncoder: object["has_h264_videotoolbox_encoder"] as? Bool ?? false,
                hasLibvpxVp9Encoder: object["has_libvpx_vp9_encoder"] as? Bool ?? false
            )
        }

        public var canEncodeH264: Bool {
            hasH264Encoder || hasLibx264Encoder || hasH264VideoToolboxEncoder
        }
    }

    public struct Plan: Equatable {
        public let requestJson: String
        public let op: String
        public let container: String
        public let videoCodec: String
        public let fallbackReason: String?
    }

    public static func plan(
        preferredOp: String,
        inputFileId: String,
        quality: String = "medium",
        resolutionPreset: String = "720p",
        capabilities: Capabilities
    ) throws -> Plan {
        if capabilities.canEncodeH264 {
            return Plan(
                requestJson: try requestJson(
                    op: preferredOp,
                    inputFileId: inputFileId,
                    quality: quality,
                    resolutionPreset: resolutionPreset,
                    audioCodec: "none"
                ),
                op: preferredOp,
                container: "mp4",
                videoCodec: "h264",
                fallbackReason: nil
            )
        }

        if capabilities.hasLibvpxVp9Encoder {
            return Plan(
                requestJson: try requestJson(
                    op: "export_webm",
                    inputFileId: inputFileId,
                    quality: quality,
                    resolutionPreset: resolutionPreset,
                    videoCodec: "vp9",
                    audioCodec: "none",
                    container: "webm"
                ),
                op: "export_webm",
                container: "webm",
                videoCodec: "vp9",
                fallbackReason: "H.264 encoder unavailable; falling back to libvpx-vp9 WebM export"
            )
        }

        throw NSError(domain: "MpFfmpegVideoEditorRequestBuilder", code: 2, userInfo: [
            NSLocalizedDescriptionKey: "linked FFmpeg has no available H.264 or libvpx-vp9 video encoder",
        ])
    }

    public static func localFilePlan(
        preferredOp: String,
        inputLocalPath: String,
        quality: String = "medium",
        resolutionPreset: String = "720p",
        capabilities: Capabilities
    ) throws -> Plan {
        if capabilities.canEncodeH264 {
            return Plan(
                requestJson: try requestJson(
                    op: preferredOp,
                    inputLocalPath: inputLocalPath,
                    quality: quality,
                    resolutionPreset: resolutionPreset,
                    audioCodec: "none"
                ),
                op: preferredOp,
                container: "mp4",
                videoCodec: "h264",
                fallbackReason: nil
            )
        }

        if capabilities.hasLibvpxVp9Encoder {
            return Plan(
                requestJson: try requestJson(
                    op: "export_webm",
                    inputLocalPath: inputLocalPath,
                    quality: quality,
                    resolutionPreset: resolutionPreset,
                    videoCodec: "vp9",
                    audioCodec: "none",
                    container: "webm"
                ),
                op: "export_webm",
                container: "webm",
                videoCodec: "vp9",
                fallbackReason: "H.264 encoder unavailable; falling back to libvpx-vp9 WebM export"
            )
        }

        throw NSError(domain: "MpFfmpegVideoEditorRequestBuilder", code: 2, userInfo: [
            NSLocalizedDescriptionKey: "linked FFmpeg has no available H.264 or libvpx-vp9 video encoder",
        ])
    }

    public static func requestJson(
        op: String,
        inputFileId: String,
        quality: String = "medium",
        resolutionPreset: String = "720p",
        videoCodec: String = "h264",
        audioCodec: String = "copy",
        container: String = "mp4"
    ) throws -> String {
        let value: [String: Any] = [
            "op": op,
            "input": [
                "kind": "cached_file",
                "file_id": inputFileId,
            ],
            "options": [
                "video_codec": videoCodec,
                "audio_codec": audioCodec,
                "container": container,
                "quality": quality,
                "resolution_preset": resolutionPreset,
                "is_min_bitrate_check_enabled": true,
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    public static func requestJson(
        op: String,
        inputLocalPath: String,
        quality: String = "medium",
        resolutionPreset: String = "720p",
        videoCodec: String = "h264",
        audioCodec: String = "copy",
        container: String = "mp4"
    ) throws -> String {
        let value: [String: Any] = [
            "op": op,
            "input": [
                "kind": "local_file",
                "local_path": inputLocalPath,
            ],
            "options": [
                "video_codec": videoCodec,
                "audio_codec": audioCodec,
                "container": container,
                "quality": quality,
                "resolution_preset": resolutionPreset,
                "is_min_bitrate_check_enabled": true,
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }
}
