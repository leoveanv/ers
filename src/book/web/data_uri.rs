use super::super::BookAsset;
use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};

struct DataImageUri<'a> {
    media_type: &'a str,
    is_base64: bool,
    payload: &'a str,
}

fn parse_data_image_uri(uri: &str) -> Option<DataImageUri<'_>> {
    let trimmed = uri.trim();
    let scheme = trimmed.get(..5)?;
    if !scheme.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (header, payload) = trimmed[5..].split_once(',')?;
    let mut parts = header.split(';');
    let media_type = parts.next()?.trim();
    let prefix = media_type.get(..6)?;
    if !prefix.eq_ignore_ascii_case("image/") || media_type.len() == 6 {
        return None;
    }
    let is_base64 = parts.any(|part| part.trim().eq_ignore_ascii_case("base64"));
    Some(DataImageUri {
        media_type,
        is_base64,
        payload,
    })
}

pub(super) fn is_data_image_uri(uri: &str) -> bool {
    parse_data_image_uri(uri).is_some()
}

fn image_extension_for_media_type(media_type: &str) -> &'static str {
    if media_type.eq_ignore_ascii_case("image/png") {
        "png"
    } else if media_type.eq_ignore_ascii_case("image/jpeg")
        || media_type.eq_ignore_ascii_case("image/jpg")
    {
        "jpg"
    } else if media_type.eq_ignore_ascii_case("image/gif") {
        "gif"
    } else if media_type.eq_ignore_ascii_case("image/webp") {
        "webp"
    } else if media_type.eq_ignore_ascii_case("image/svg+xml") {
        "svg"
    } else if media_type.eq_ignore_ascii_case("image/bmp") {
        "bmp"
    } else if media_type.eq_ignore_ascii_case("image/x-icon")
        || media_type.eq_ignore_ascii_case("image/vnd.microsoft.icon")
    {
        "ico"
    } else if media_type.eq_ignore_ascii_case("image/avif") {
        "avif"
    } else {
        "bin"
    }
}

fn decode_base64_payload(payload: &str, bytes_max: u64) -> Result<Vec<u8>> {
    let encoded_len = payload
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .count();
    if encoded_len as u64 > bytes_max.saturating_mul(4) / 3 + 4 {
        return Err(Error::Compatibility(
            "The inline image exceeds its size limit.".into(),
        ));
    }
    let bytes = if payload.bytes().any(|byte| byte.is_ascii_whitespace()) {
        let cleaned: String = payload
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect();
        STANDARD.decode(&cleaned)
    } else {
        STANDARD.decode(payload)
    }
    .map_err(|error| Error::Compatibility(format!("Invalid inline image data: {error}")))?;
    if bytes.len() as u64 > bytes_max {
        return Err(Error::Compatibility(
            "The inline image exceeds its size limit.".into(),
        ));
    }
    Ok(bytes)
}

fn decode_raw_payload(payload: &str, bytes_max: u64) -> Result<Vec<u8>> {
    if payload.len() as u64 > bytes_max {
        return Err(Error::Compatibility(
            "The inline image exceeds its size limit.".into(),
        ));
    }
    Ok(payload.as_bytes().to_vec())
}

pub(super) fn decode_data_image_uri(uri: &str, bytes_max: u64) -> Result<BookAsset> {
    let parsed = parse_data_image_uri(uri)
        .ok_or_else(|| Error::Compatibility("Invalid inline image URI.".into()))?;
    let bytes = if parsed.is_base64 {
        decode_base64_payload(parsed.payload, bytes_max)?
    } else {
        decode_raw_payload(parsed.payload, bytes_max)?
    };
    let extension = image_extension_for_media_type(parsed.media_type);
    Ok(BookAsset {
        name: format!("image.{extension}"),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::{decode_data_image_uri, is_data_image_uri};

    #[test]
    fn decodes_base64_and_raw_inline_image_uris() {
        let asset = decode_data_image_uri("data:image/png;base64,aW1h\nZ2U=", 64).unwrap();
        assert_eq!(asset.name, "image.png");
        assert_eq!(asset.bytes, b"image");

        let svg = decode_data_image_uri(
            "DATA:IMAGE/SVG+XML;charset=utf-8,<svg xmlns='http://www.w3.org/2000/svg'/>",
            128,
        )
        .unwrap();
        assert_eq!(svg.name, "image.svg");
        assert_eq!(svg.bytes, b"<svg xmlns='http://www.w3.org/2000/svg'/>");
    }

    #[test]
    fn rejects_non_image_or_oversized_data_uris() {
        assert!(!is_data_image_uri("data:text/html,<p>hi</p>"));
        assert!(!is_data_image_uri("https://example.com/image.png"));
        assert!(decode_data_image_uri("data:image/png;base64,aW1hZ2U=", 4).is_err());
        assert!(decode_data_image_uri("data:image/png;base64,not-valid-base64!!!", 64).is_err());
    }
}
