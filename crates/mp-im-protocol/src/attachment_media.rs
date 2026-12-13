//! File signatures shared by the standalone IM client and file host.

/// Classifies supported media signatures and serves all other bytes as a generic attachment.
pub fn standalone_attachment_mime(data: &[u8]) -> &'static str {
    match data {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => "audio/wav",
        [b'f', b'L', b'a', b'C', ..] => "audio/flac",
        [b'I', b'D', b'3', ..] => "audio/mpeg",
        [_, _, _, _, b'f', b't', b'y', b'p', b'M', b'4', b'A', b' ', ..] => "audio/mp4",
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', b'f', ..] => "image/avif",
        [_, _, _, _, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', ..]
        | [_, _, _, _, b'f', b't', b'y', b'p', b'm', b'p', b'4', b'1' | b'2', ..] => "video/mp4",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => webm_mime(data).unwrap_or("application/octet-stream"),
        _ => "application/octet-stream",
    }
}

const MAX_EBML_METADATA_ELEMENTS: usize = 256;

struct EbmlElement<'a> {
    id: u32,
    contents: &'a [u8],
    unknown_size: bool,
}

/// Reads an EBML variable-length integer with its marker intact.
fn ebml_vint(data: &[u8], maximum_width: usize) -> Option<(u64, usize)> {
    let width = data.first()?.leading_zeros() as usize + 1;
    if width > maximum_width {
        return None;
    }
    let value = data
        .get(..width)?
        .iter()
        .fold(0, |value, &byte| (value << 8) | u64::from(byte));
    Some((value, width))
}

/// Splits one EBML element from its siblings without scanning the element body.
fn ebml_element(data: &[u8]) -> Option<(EbmlElement<'_>, &[u8])> {
    let (id, id_width) = ebml_vint(data, 4)?;
    let (encoded_size, size_width) = ebml_vint(data.get(id_width..)?, 8)?;
    let size_mask = (1_u64 << (7 * size_width)) - 1;
    let size = encoded_size & size_mask;
    let tail = data.get(id_width + size_width..)?;
    let unknown_size = size == size_mask;
    let (contents, siblings) = if unknown_size {
        (tail, &[][..])
    } else {
        tail.split_at_checked(usize::try_from(size).ok()?)?
    };
    Some((
        EbmlElement {
            id: id as u32,
            contents,
            unknown_size,
        },
        siblings,
    ))
}

/// Finds a direct child by ID, skipping opaque elements and bounding the search.
fn ebml_child(mut input: &[u8], id: u32) -> Option<EbmlElement<'_>> {
    for _ in 0..MAX_EBML_METADATA_ELEMENTS {
        let (element, siblings) = ebml_element(input)?;
        if element.id == id {
            return Some(element);
        }
        input = siblings;
    }
    None
}

/// Distinguishes WebM audio and video using the declared tracks, including live recordings.
fn webm_mime(data: &[u8]) -> Option<&'static str> {
    const DOC_TYPE: u32 = 0x4282;
    const SEGMENT: u32 = 0x1853_8067;
    const TRACKS: u32 = 0x1654_ae6b;
    const TRACK_ENTRY: u32 = 0xae;
    const TRACK_TYPE: u32 = 0x83;
    let (header, rest) = ebml_element(data)?;
    let doctype = ebml_child(header.contents, DOC_TYPE)?;
    if header.unknown_size || doctype.unknown_size || doctype.contents != b"webm" {
        return None;
    }
    let segment = ebml_child(rest, SEGMENT)?;
    let tracks = ebml_child(segment.contents, TRACKS)?;
    if tracks.unknown_size {
        return None;
    }
    let mut entries = tracks.contents;
    let mut mime = None;
    for _ in 0..MAX_EBML_METADATA_ELEMENTS {
        if entries.is_empty() {
            return mime;
        }
        let (entry, siblings) = ebml_element(entries)?;
        if entry.unknown_size {
            return None;
        }
        entries = siblings;
        if entry.id != TRACK_ENTRY {
            continue;
        }
        let track_type = ebml_child(entry.contents, TRACK_TYPE)?;
        let (&value, padding) = track_type.contents.split_last()?;
        if track_type.unknown_size || padding.len() >= 8 || padding.iter().any(|&byte| byte != 0) {
            return None;
        }
        match value {
            1 => mime = Some("video/webm"),
            2 if mime.is_none() => mime = Some("audio/webm"),
            _ => {}
        }
    }
    entries.is_empty().then_some(mime).flatten()
}

#[cfg(test)]
mod tests {
    use super::standalone_attachment_mime;

    /// Encodes a small EBML fixture element with a one-octet data size.
    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        assert!(body.len() < 127);
        [id, &[0x80 | body.len() as u8], body].concat()
    }

    /// Builds the header and the track metadata needed for MIME detection.
    fn webm(doc_type: &[u8], track_types: &[u8], streaming: bool) -> Vec<u8> {
        let header = element(&[0x1a, 0x45, 0xdf, 0xa3], &element(&[0x42, 0x82], doc_type));
        let entries: Vec<_> = track_types
            .iter()
            .flat_map(|kind| element(&[0xae], &element(&[0x83], &[*kind])))
            .collect();
        let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &entries);
        let segment_id = [0x18, 0x53, 0x80, 0x67];
        let segment = if streaming {
            [
                &segment_id[..],
                &[0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
                &tracks,
            ]
            .concat()
        } else {
            element(&segment_id, &tracks)
        };
        [header, segment].concat()
    }

    #[test]
    fn recognizes_webm_audio_and_prefers_video_when_both_tracks_are_present() {
        assert_eq!(
            standalone_attachment_mime(&webm(b"webm", &[2], false)),
            "audio/webm"
        );
        assert_eq!(
            standalone_attachment_mime(&webm(b"webm", &[2, 1], false)),
            "video/webm"
        );
        assert_eq!(
            standalone_attachment_mime(&webm(b"webm", &[1], true)),
            "video/webm"
        );
        assert_eq!(
            standalone_attachment_mime(&webm(b"webm", &[2], true)),
            "audio/webm"
        );
    }

    #[test]
    fn leaves_other_ebml_and_incomplete_track_metadata_download_only() {
        for bytes in [
            webm(b"matroska", &[1], false),
            webm(b"WEBM", &[1], false),
            webm(b"webm", &[0x11], true),
            webm(b"webm", &[], false),
        ] {
            assert_eq!(
                standalone_attachment_mime(&bytes),
                "application/octet-stream"
            );
        }
        let file = webm(b"webm", &[2], true);
        for len in 0..file.len() {
            assert_eq!(
                standalone_attachment_mime(&file[..len]),
                "application/octet-stream"
            );
        }
    }

    #[test]
    fn ignores_webm_metadata_signatures_inside_opaque_elements() {
        let inner_doc_type = element(&[0x42, 0x82], b"webm");
        let header = element(
            &[0x1a, 0x45, 0xdf, 0xa3],
            &element(&[0xec], &inner_doc_type),
        );
        let audio = webm(b"webm", &[2], false);
        let forged = [&header[..], &audio[12..]].concat();
        assert_eq!(
            standalone_attachment_mime(&forged),
            "application/octet-stream"
        );
        assert_eq!(
            standalone_attachment_mime(b"<!doctype html>webm"),
            "application/octet-stream"
        );
    }
}
