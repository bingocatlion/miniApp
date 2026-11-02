//! File media metadata wire types (f6 task 2.2).
//!
//! With `im` these are the im-protocol protobuf types used by the IM file RPC. Builds without
//! `im` do not link im-protocol, but the media pipeline still describes uploads with the same
//! shapes (cover / thumbnail roles, variant types, probe metadata), so this module defines
//! field-for-field mirrors of `types.proto` (`FileMediaMetadata`, `FileMediaRelation`,
//! `FileMediaRoleValue`, `FileVariantTypeValue`) with the same names and discriminants.

// The mirrors are complete wire types; not every variant is constructed without `im`.
#![cfg_attr(not(feature = "im"), allow(dead_code))]

#[cfg(feature = "im")]
pub use im_protocol::protocol::{
    FileMediaMetadata, FileMediaRelation, FileMediaRoleValue, FileVariantTypeValue,
};

/// Probe metadata of a media file (mirror of `types.proto` `FileMediaMetadata`).
#[cfg(not(feature = "im"))]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMediaMetadata {
    /// Duration in milliseconds.
    pub duration_ms: Option<i64>,
    /// Width in pixels.
    pub width: Option<u32>,
    /// Height in pixels.
    pub height: Option<u32>,
    /// Bit rate in bits per second.
    pub bitrate: Option<u64>,
    /// Frames per second.
    pub frame_rate: Option<f32>,
    /// Video codec name.
    pub video_codec: Option<String>,
    /// Audio codec name.
    pub audio_codec: Option<String>,
    /// Container format name.
    pub container: Option<String>,
    /// Display rotation in degrees.
    pub rotation_degrees: Option<i32>,
}

/// Relation of a derived file to its source (mirror of `types.proto` `FileMediaRelation`).
#[cfg(not(feature = "im"))]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMediaRelation {
    /// [`FileMediaRoleValue`] as `i32`.
    pub media_role: i32,
    /// Relation flag bits.
    pub relation_flags: u32,
    /// [`FileVariantTypeValue`] as `i32`.
    pub variant_type: i32,
    /// Hash of the variant parameters.
    pub variant_param_hash: u64,
    /// Source file UUID.
    pub source_uuid: String,
    /// Source file id.
    pub source_file_id: Option<String>,
    /// Cover file id.
    pub cover_file_id: Option<String>,
    /// Cover parameters as JSON.
    pub cover_params_json: Option<String>,
}

/// Media role of a file (mirror of `types.proto` `FileMediaRoleValue`).
#[cfg(not(feature = "im"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
#[allow(clippy::enum_variant_names)] // names mirror the protobuf enum
pub enum FileMediaRoleValue {
    /// Not set.
    FileMediaRoleUnspecified = 0,
    /// The original upload.
    FileMediaRoleOriginal = 1,
    /// A cover image.
    FileMediaRoleCover = 2,
    /// A thumbnail.
    FileMediaRoleThumbnail = 3,
    /// A preview.
    FileMediaRolePreview = 4,
}

/// Variant type of a derived file (mirror of `types.proto` `FileVariantTypeValue`).
#[cfg(not(feature = "im"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
#[allow(clippy::enum_variant_names)] // names mirror the protobuf enum
pub enum FileVariantTypeValue {
    /// Not set.
    FileVariantTypeUnspecified = 0,
    /// The original file.
    FileVariantTypeOriginal = 1,
    /// A video cover frame.
    FileVariantTypeVideoCover = 10,
    /// A cropped image.
    FileVariantTypeImageCrop = 20,
    /// A compressed image.
    FileVariantTypeImageCompress = 21,
    /// The first WebM frame as PNG.
    FileVariantTypeWebmFirstFramePng = 30,
    /// A WebM frame sequence.
    FileVariantTypeWebmFrameSequence = 31,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_keep_protobuf_discriminants() {
        assert_eq!(FileMediaRoleValue::FileMediaRoleOriginal as i32, 1);
        assert_eq!(FileMediaRoleValue::FileMediaRoleCover as i32, 2);
        assert_eq!(FileVariantTypeValue::FileVariantTypeVideoCover as i32, 10);
        assert_eq!(
            FileVariantTypeValue::FileVariantTypeWebmFrameSequence as i32,
            31
        );
        assert_eq!(FileMediaRelation::default().media_role, 0);
        assert_eq!(FileMediaMetadata::default().width, None);
    }
}
