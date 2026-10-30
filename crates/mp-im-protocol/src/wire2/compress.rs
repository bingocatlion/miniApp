//! Bounded zstd for COMPRESSED message bodies (wire2-spec §7, RFC 8878).
//!
//! The receiver parses the zstd frame header first: no Frame_Content_Size, a reserved bit or a dictionary id
//! is `MSG_COMPRESSION_INVALID`; a declared size above `min(4 MiB, max(64 KiB, 16 × compressed_len))` is
//! `MSG_DECOMPRESS_LIMIT` *before* any byte is inflated; the inflated length must equal the declaration.
//! Native targets compress and decompress with libzstd; wasm32 decodes with the pure-Rust `ruzstd`
//! ([`bounded_decompress_pure`]) and never compresses (sending uncompressed is always allowed, §7).

use super::message::MessageLimits;
use super::reason::{WireError, WireReason, WireResult};

/// zstd frame magic (little-endian on the wire).
pub const ZSTD_MAGIC: u32 = 0xFD2F_B528;

/// Parse the zstd frame header and return the declared Frame_Content_Size.
pub fn zstd_declared_size(frame: &[u8]) -> WireResult<u64> {
    if frame.len() < 6 || u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) != ZSTD_MAGIC
    {
        return Err(err(WireReason::MsgCompressionInvalid, "not a zstd frame"));
    }
    let fhd = frame[4];
    let fcs_flag = fhd >> 6;
    let single_segment = (fhd >> 5) & 1 == 1;
    let dict_flag = fhd & 0x03;
    if (fhd >> 3) & 1 == 1 {
        return Err(err(WireReason::MsgCompressionInvalid, "reserved FHD bit"));
    }
    if dict_flag != 0 {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "zstd dictionaries are not negotiated in wire 2.0",
        ));
    }
    let fcs_size = match fcs_flag {
        0 if single_segment => 1,
        0 => 0,
        1 => 2,
        2 => 4,
        _ => 8,
    };
    if fcs_size == 0 {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "Frame_Content_Size is mandatory",
        ));
    }
    let off = 5 + usize::from(!single_segment);
    if frame.len() < off + fcs_size {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "truncated zstd header",
        ));
    }
    let b = &frame[off..off + fcs_size];
    Ok(match fcs_size {
        1 => u64::from(b[0]),
        2 => u64::from(u16::from_le_bytes([b[0], b[1]])) + 256,
        4 => u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        _ => u64::from_le_bytes(b.try_into().expect("8 bytes")),
    })
}

/// Allowed decompressed size for a compressed body of `compressed_len` bytes.
pub fn allowed_decompressed(compressed_len: usize, limits: &MessageLimits) -> u64 {
    let ratio = (limits.max_ratio as u64).saturating_mul(compressed_len as u64);
    (limits.max_decompressed as u64).min(ratio.max(limits.ratio_floor as u64))
}

/// Bounded decompression (declared size checked before inflating; output must equal the declaration).
pub fn bounded_decompress(frame: &[u8], limits: &MessageLimits) -> WireResult<Vec<u8>> {
    let declared = zstd_declared_size(frame)?;
    let allowed = allowed_decompressed(frame.len(), limits);
    if declared > allowed {
        return Err(err(
            WireReason::MsgDecompressLimit,
            format!("declared {declared} > allowed {allowed}"),
        ));
    }
    inflate(frame, declared as usize)
}

#[cfg(not(target_arch = "wasm32"))]
fn inflate(frame: &[u8], declared: usize) -> WireResult<Vec<u8>> {
    let out = zstd::bulk::decompress(frame, declared.max(1))
        .map_err(|e| err(WireReason::MsgCompressionInvalid, format!("zstd: {e}")))?;
    if out.len() != declared {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "content size mismatch",
        ));
    }
    Ok(out)
}

#[cfg(target_arch = "wasm32")]
fn inflate(frame: &[u8], declared: usize) -> WireResult<Vec<u8>> {
    inflate_pure(frame, declared)
}

/// Bounded decompression with the pure-Rust decoder (`ruzstd`). This is the wasm32 decode path (wasm clients may
/// therefore offer zstd: they decode COMPRESSED bodies but never compress, which the spec allows); it is compiled
/// on every target so native tests exercise exactly the code wasm runs. Same rules as [`bounded_decompress`].
pub fn bounded_decompress_pure(frame: &[u8], limits: &MessageLimits) -> WireResult<Vec<u8>> {
    let declared = zstd_declared_size(frame)?;
    let allowed = allowed_decompressed(frame.len(), limits);
    if declared > allowed {
        return Err(err(
            WireReason::MsgDecompressLimit,
            format!("declared {declared} > allowed {allowed}"),
        ));
    }
    inflate_pure(frame, declared as usize)
}

/// ruzstd inflate of one frame, reading at most `declared + 1` bytes (never more than the checked budget).
fn inflate_pure(frame: &[u8], declared: usize) -> WireResult<Vec<u8>> {
    use std::io::Read;
    let mut source = frame;
    let decoder = ruzstd::decoding::StreamingDecoder::new(&mut source).map_err(|e| {
        err(
            WireReason::MsgCompressionInvalid,
            format!("zstd header: {e}"),
        )
    })?;
    let mut out = Vec::with_capacity(declared);
    decoder
        .take(declared as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| err(WireReason::MsgCompressionInvalid, format!("zstd: {e}")))?;
    if out.len() != declared {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "content size mismatch",
        ));
    }
    if !source.is_empty() {
        return Err(err(
            WireReason::MsgCompressionInvalid,
            "trailing bytes after the zstd frame",
        ));
    }
    Ok(out)
}

/// Compress `body` with Frame_Content_Size and no checksum/dictionary; `None` when it does not shrink or the
/// target has no zstd.
pub fn compress_body(body: &[u8]) -> Option<Vec<u8>> {
    deflate(body).filter(|z| z.len() < body.len())
}

#[cfg(not(target_arch = "wasm32"))]
fn deflate(body: &[u8]) -> Option<Vec<u8>> {
    use zstd::zstd_safe::CParameter;
    let mut c = zstd::bulk::Compressor::new(3).ok()?;
    c.set_parameter(CParameter::ContentSizeFlag(true)).ok()?;
    c.set_parameter(CParameter::ChecksumFlag(false)).ok()?;
    c.set_parameter(CParameter::DictIdFlag(false)).ok()?;
    c.compress(body).ok()
}

#[cfg(target_arch = "wasm32")]
fn deflate(_body: &[u8]) -> Option<Vec<u8>> {
    None
}

/// Whether this build can decode COMPRESSED bodies (and may therefore offer zstd): every target (wasm32 decodes
/// with ruzstd and never compresses outbound bodies).
pub fn zstd_available() -> bool {
    true
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moderately compressible text (xorshift over a 16-letter alphabet: ~2x, inside the 16x ratio budget).
    fn text(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                b"abcdefghijklmnop"[(x >> 60) as usize]
            })
            .collect()
    }

    #[test]
    fn pure_decoder_inflates_what_the_native_encoder_produced() {
        for n in [1_024usize, 8_192, 300_000] {
            let body = text(n);
            let z = compress_body(&body).expect("text compresses");
            assert_eq!(
                bounded_decompress_pure(&z, &MessageLimits::AUTHENTICATED).unwrap(),
                body,
                "{n} bytes"
            );
            assert_eq!(
                bounded_decompress(&z, &MessageLimits::AUTHENTICATED).unwrap(),
                body
            );
        }
    }

    #[test]
    fn pure_decoder_checks_the_declared_size_before_inflating() {
        let body = vec![0u8; 1_048_576];
        let z = compress_body(&body).unwrap();
        assert!(
            z.len() * 16 < body.len(),
            "zeros compress far beyond the 16x ratio"
        );
        let e = bounded_decompress_pure(&z, &MessageLimits::AUTHENTICATED).unwrap_err();
        assert_eq!(e.reason, WireReason::MsgDecompressLimit);
        assert_eq!(
            bounded_decompress(&z, &MessageLimits::AUTHENTICATED)
                .unwrap_err()
                .reason,
            WireReason::MsgDecompressLimit
        );
    }

    #[test]
    fn pure_decoder_rejects_invalid_frames_and_size_lies() {
        let limits = MessageLimits::AUTHENTICATED;
        assert_eq!(
            bounded_decompress_pure(b"not-zstd", &limits)
                .unwrap_err()
                .reason,
            WireReason::MsgCompressionInvalid
        );
        let body = text(4_096);
        let mut z = compress_body(&body).unwrap();
        // corrupt the payload after the header: must fail (never return partial output)
        let n = z.len();
        z[n - 3] ^= 0xff;
        z[n / 2] ^= 0xff;
        assert!(bounded_decompress_pure(&z, &limits).is_err());
        // truncated frame
        let z = compress_body(&body).unwrap();
        assert_eq!(
            bounded_decompress_pure(&z[..z.len() / 2], &limits)
                .unwrap_err()
                .reason,
            WireReason::MsgCompressionInvalid
        );
    }

    #[test]
    fn decoding_is_available_on_every_target() {
        assert!(
            zstd_available(),
            "native and wasm32 both decode (wasm via ruzstd)"
        );
    }
}
