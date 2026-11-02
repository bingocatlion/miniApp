//! C string conversion and log scrubbing helpers.

use crate::error::FfiError;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

/// Reads a required NUL-terminated UTF-8 string.
///
/// Input: a C pointer and the parameter name used in `details.fields`.
/// Output: the owned string, or 1001 when the pointer is null or the bytes are not UTF-8.
///
/// # Safety
/// `ptr` must be null or point to a NUL-terminated buffer valid for the duration of the call.
pub unsafe fn read_str(ptr: *const c_char, field: &str) -> Result<String, FfiError> {
    if ptr.is_null() {
        return Err(FfiError::invalid_params(&[field]));
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map(str::to_owned)
        .map_err(|_| FfiError::invalid_params(&[field]))
}

/// Reads an optional NUL-terminated UTF-8 string (null → `None`).
///
/// # Safety
/// Same as [`read_str`].
pub unsafe fn read_opt_str(ptr: *const c_char, field: &str) -> Result<Option<String>, FfiError> {
    if ptr.is_null() {
        return Ok(None);
    }
    read_str(ptr, field).map(Some)
}

/// Converts a Rust string into a caller-owned C string (free with `mp_sdk_ffi_free_string`).
///
/// Interior NUL bytes cannot be represented in a C string; they are dropped rather than failing,
/// because every string produced here is serde JSON (which escapes NUL as `\u0000`).
pub fn into_c_string(value: String) -> *mut c_char {
    let cleaned = if value.contains('\0') {
        value.replace('\0', "")
    } else {
        value
    };
    CString::new(cleaned)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Builds a borrowed C string for a callback argument (interior NUL dropped, see [`into_c_string`]).
pub fn to_cstring(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

/// Token prefixes masked in logs (`ids-time-config.md` §1).
const SECRET_PREFIXES: [&str; 6] = ["mplt_", "mpmt_", "mpat_", "mprt_", "mpdv_", "hk_"];

/// Masks token-like substrings so logs never carry ticket / token plaintext.
///
/// Every run starting with a known prefix keeps the prefix and replaces the rest with `***`.
pub fn scrub(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    'outer: while !rest.is_empty() {
        for prefix in SECRET_PREFIXES {
            if rest.starts_with(prefix) {
                out.push_str(prefix);
                out.push_str("***");
                let tail = &rest[prefix.len()..];
                let end = tail
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .unwrap_or(tail.len());
                rest = &tail[end..];
                continue 'outer;
            }
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_str_rejects_null_and_invalid_utf8() {
        let err = unsafe { read_str(std::ptr::null(), "module") }.expect_err("null");
        assert_eq!(err.code, 1001);
        let bad = [0xffu8, 0xfe, 0];
        let err = unsafe { read_str(bad.as_ptr().cast(), "module") }.expect_err("utf8");
        assert_eq!(err.details.expect("details")["fields"][0], "module");
    }

    #[test]
    fn read_opt_str_maps_null_to_none() {
        assert_eq!(unsafe { read_opt_str(std::ptr::null(), "x") }, Ok(None));
        let s = CString::new("abc").expect("cstring");
        assert_eq!(
            unsafe { read_opt_str(s.as_ptr(), "x") },
            Ok(Some("abc".into()))
        );
    }

    #[test]
    fn into_c_string_round_trips_and_strips_nul() {
        let p = into_c_string("a\0b".into());
        let back = unsafe { CString::from_raw(p) };
        assert_eq!(back.to_str().expect("utf8"), "ab");
    }

    #[test]
    fn scrub_masks_tokens_and_keeps_text() {
        assert_eq!(scrub("ticket=mplt_abc-123 app=x"), "ticket=mplt_*** app=x");
        assert_eq!(scrub("中文 mpat_Z9"), "中文 mpat_***");
        assert_eq!(scrub("plain"), "plain");
    }
}
