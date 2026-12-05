use std::io::Read;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use crate::{SdkError, SdkResult};

use super::types::{AnimationFormat, AnimationSource};

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
const MAX_DECOMPRESSED_TGS_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct PreparedAnimationSource {
    pub source_hash: String,
    pub format: AnimationFormat,
    /// Normalized JSON for Lottie/TGS. The manager leaves it empty for APNG.
    pub json: Vec<u8>,
    pub source_size_bytes: u64,
    pub cache_key_hint: Option<String>,
}

pub fn prepare_animation_source(source: AnimationSource) -> SdkResult<PreparedAnimationSource> {
    if source.bytes.is_empty() {
        return Err(SdkError::invalid_input(
            "animation source bytes cannot be empty",
        ));
    }

    let source_hash = sha256_hex(&source.bytes);
    let source_size_bytes = source.bytes.len() as u64;
    let (format, json) = if is_tgs_bytes(&source.bytes) {
        (AnimationFormat::Tgs, decompress_tgs(&source.bytes)?)
    } else {
        (AnimationFormat::LottieJson, source.bytes)
    };

    validate_lottie_json(&json)?;

    Ok(PreparedAnimationSource {
        source_hash,
        format,
        json,
        source_size_bytes,
        cache_key_hint: source.cache_key_hint,
    })
}

pub fn is_tgs_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0..2] == GZIP_MAGIC
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn decompress_tgs(bytes: &[u8]) -> SdkResult<Vec<u8>> {
    let mut decoder = GzDecoder::new(bytes);
    let mut json = Vec::new();
    decoder
        .by_ref()
        .take(MAX_DECOMPRESSED_TGS_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|err| SdkError::invalid_input(format!("invalid tgs gzip payload: {err}")))?;
    if json.len() as u64 > MAX_DECOMPRESSED_TGS_BYTES {
        return Err(SdkError::invalid_input(format!(
            "tgs payload exceeds {} bytes after decompression",
            MAX_DECOMPRESSED_TGS_BYTES
        )));
    }
    Ok(json)
}

fn validate_lottie_json(json: &[u8]) -> SdkResult<()> {
    let value: serde_json::Value = serde_json::from_slice(json)
        .map_err(|err| SdkError::invalid_input(format!("invalid lottie json: {err}")))?;
    if !value.is_object() {
        return Err(SdkError::invalid_input(
            "lottie json root must be an object",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    use super::*;

    const MINIMAL_LOTTIE: &[u8] =
        br#"{"v":"5.7.0","w":64,"h":64,"fr":30,"ip":0,"op":60,"layers":[]}"#;

    #[test]
    fn prepares_plain_lottie_json() {
        let prepared = prepare_animation_source(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .expect("plain lottie source should prepare");
        assert_eq!(prepared.format, AnimationFormat::LottieJson);
        assert_eq!(prepared.json, MINIMAL_LOTTIE);
        assert_eq!(prepared.source_hash.len(), 64);
    }

    #[test]
    fn prepares_tgs_gzip_lottie_json() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(MINIMAL_LOTTIE).unwrap();
        let compressed = encoder.finish().unwrap();

        let prepared = prepare_animation_source(AnimationSource::from_bytes(compressed))
            .expect("tgs source should prepare");
        assert_eq!(prepared.format, AnimationFormat::Tgs);
        assert_eq!(prepared.json, MINIMAL_LOTTIE);
    }

    #[test]
    fn rejects_invalid_json() {
        let err = prepare_animation_source(AnimationSource::from_bytes(b"not json".to_vec()))
            .expect_err("invalid json must fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }
}
