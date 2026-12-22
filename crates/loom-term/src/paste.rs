use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

const BASE64_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Extracts and decodes an image from an HTML-wrapped `data:image/...;base64,...`
/// clipboard payload, such as the HTML that MS Teams and Chromium-based apps
/// place on the clipboard when copying an image:
///
/// ```html
/// <html><head></head><body><img src="data:image/png;base64,..." alt=""></body></html>
/// ```
///
/// Returns `None` if the input contains visible text outside HTML tags,
/// non-wrapper tags, multiple `<img>` elements, a non-data-URI `src`, an
/// unsupported image MIME type, or invalid/empty base64 data.
pub fn extract_html_data_image(text: &str) -> Option<(Vec<u8>, &'static str)> {
    let s = text.trim().trim_start_matches('\u{feff}').trim();
    if !s.starts_with('<') || !s.ends_with('>') {
        return None;
    }

    let bytes = s.as_bytes();
    let mut i = 0;
    let mut img_src: Option<&str> = None;

    while i < bytes.len() {
        // Skip ASCII whitespace between tags.
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        // Any visible text outside tags means this is not a pure copied image.
        if bytes[i] != b'<' {
            return None;
        }

        // HTML comment: <!-- ... -->
        if bytes[i..].starts_with(b"<!--") {
            let end_rel = s[i + 4..].find("-->")?;
            i = i + 4 + end_rel + 3;
            continue;
        }

        // Declaration such as <!DOCTYPE html>
        if bytes[i..].starts_with(b"<!") {
            let end_rel = s[i + 2..].find('>')?;
            i = i + 2 + end_rel + 1;
            continue;
        }

        // Regular HTML tag: scan to closing '>' while respecting quoted attributes.
        let tag_start = i + 1;
        let tag_end = find_tag_end(bytes, tag_start)?;
        let tag_inner = s[tag_start..tag_end].trim();
        i = tag_end + 1;

        if tag_inner.is_empty() {
            return None;
        }

        let (is_closing, rest) = match tag_inner.strip_prefix('/') {
            Some(r) => (true, r.trim_start()),
            None => (false, tag_inner),
        };

        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(rest.len());
        let tag_name = &rest[..name_end];
        if tag_name.is_empty() {
            return None;
        }

        if tag_name.eq_ignore_ascii_case("img") {
            if is_closing || img_src.is_some() {
                return None;
            }
            let attrs = &rest[name_end..];
            let src = find_attr(attrs, "src")?;
            img_src = Some(src);
        } else if is_allowed_wrapper_tag(tag_name) {
            continue;
        } else {
            return None;
        }
    }

    let src = img_src?;
    decode_data_image_uri(src)
}

fn is_allowed_wrapper_tag(name: &str) -> bool {
    name.eq_ignore_ascii_case("html")
        || name.eq_ignore_ascii_case("head")
        || name.eq_ignore_ascii_case("meta")
        || name.eq_ignore_ascii_case("body")
        || name.eq_ignore_ascii_case("div")
        || name.eq_ignore_ascii_case("span")
        || name.eq_ignore_ascii_case("p")
        || name.eq_ignore_ascii_case("figure")
        || name.eq_ignore_ascii_case("a")
        || name.eq_ignore_ascii_case("br")
}

/// Finds the byte index of the closing `>` for a tag starting after `<`,
/// ignoring `>` inside single- or double-quoted attribute values.
fn find_tag_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// Extracts the value of an HTML attribute named `target` (case-insensitive)
/// from the attribute slice of an opening tag.
fn find_attr<'a>(attrs: &'a str, target: &str) -> Option<&'a str> {
    let bytes = attrs.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &attrs[name_start..i];

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                ""
            } else if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                let val = &attrs[val_start..i];
                i += 1;
                val
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                &attrs[val_start..i]
            }
        } else {
            ""
        };

        if name.eq_ignore_ascii_case(target) {
            return Some(value);
        }
    }

    None
}

fn decode_data_image_uri(uri: &str) -> Option<(Vec<u8>, &'static str)> {
    let uri = uri.trim();
    if uri.len() < 5 || !uri[..5].eq_ignore_ascii_case("data:") {
        return None;
    }
    let rest = &uri[5..];
    let (header, payload) = rest.split_once(',')?;

    let mut parts = header.split(';');
    let mime = parts.next()?.trim();
    let ext = mime_to_ext(mime)?;

    let is_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    if !is_base64 {
        return None;
    }

    let payload = payload.trim();
    if payload.is_empty() {
        return None;
    }

    let decoded = if payload.bytes().any(|b| b.is_ascii_whitespace()) {
        let cleaned: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        BASE64_ENGINE.decode(cleaned.as_bytes()).ok()?
    } else {
        BASE64_ENGINE.decode(payload.as_bytes()).ok()?
    };

    if decoded.is_empty() {
        return None;
    }

    Some((decoded, ext))
}

fn mime_to_ext(mime: &str) -> Option<&'static str> {
    if mime.eq_ignore_ascii_case("image/png") {
        Some("png")
    } else if mime.eq_ignore_ascii_case("image/jpeg") || mime.eq_ignore_ascii_case("image/jpg") {
        Some("jpg")
    } else if mime.eq_ignore_ascii_case("image/webp") {
        Some("webp")
    } else if mime.eq_ignore_ascii_case("image/gif") {
        Some("gif")
    } else if mime.eq_ignore_ascii_case("image/bmp") {
        Some("bmp")
    } else if mime.eq_ignore_ascii_case("image/tiff") {
        Some("tiff")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PNG_B64: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    #[test]
    fn extracts_ms_teams_html_png() {
        let html = format!(
            r#"<html><head></head><body><img src="data:image/png;base64,{SAMPLE_PNG_B64}" alt=""></body></html>"#
        );
        let (bytes, ext) = extract_html_data_image(&html).expect("should extract PNG");
        assert_eq!(ext, "png");
        // PNG magic header
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn extracts_chromium_fragment_and_meta_and_single_quotes() {
        let html = format!(
            "  <!DOCTYPE html><html><head><meta charset=\"utf-8\"></head>\
             <body><!--StartFragment--><img alt='screenshot' src='data:image/jpeg;base64,/9j/4AAQ' /><!--EndFragment--></body></html>  "
        );
        let (bytes, ext) = extract_html_data_image(&html).expect("should extract JPEG");
        assert_eq!(ext, "jpg");
        assert_eq!(bytes, vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]);
    }

    #[test]
    fn extracts_bare_img_tag_and_wrapped_base64() {
        let html = format!(
            "<IMG SRC=\"DATA:IMAGE/WEBP;BASE64,\nUklG\r\nRg==\">"
        );
        let (bytes, ext) = extract_html_data_image(&html).expect("should extract WEBP");
        assert_eq!(ext, "webp");
        assert_eq!(bytes, b"RIFF");
    }

    #[test]
    fn rejects_html_with_visible_text() {
        let html = format!(
            r#"<html><body>Here is an image: <img src="data:image/png;base64,{SAMPLE_PNG_B64}"></body></html>"#
        );
        assert!(extract_html_data_image(&html).is_none());
    }

    #[test]
    fn rejects_multiple_images() {
        let html = format!(
            r#"<html><body><img src="data:image/png;base64,{SAMPLE_PNG_B64}"><img src="data:image/png;base64,{SAMPLE_PNG_B64}"></body></html>"#
        );
        assert!(extract_html_data_image(&html).is_none());
    }

    #[test]
    fn rejects_non_data_uri_img() {
        let html = r#"<html><head></head><body><img src="https://example.com/a.png" alt=""></body></html>"#;
        assert!(extract_html_data_image(html).is_none());
    }

    #[test]
    fn rejects_plain_text_and_bare_data_uri() {
        assert!(extract_html_data_image("hello world").is_none());
        let bare = format!("data:image/png;base64,{SAMPLE_PNG_B64}");
        assert!(extract_html_data_image(&bare).is_none());
    }

    #[test]
    fn rejects_invalid_base64_and_unsupported_mime() {
        let bad_b64 = r#"<html><body><img src="data:image/png;base64,!!!not-base64!!!"></body></html>"#;
        assert!(extract_html_data_image(bad_b64).is_none());

        let svg = r#"<html><body><img src="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="></body></html>"#;
        assert!(extract_html_data_image(svg).is_none());
    }

    #[test]
    fn ignores_data_src_attribute() {
        let html = format!(
            r#"<html><body><img data-src="data:image/png;base64,{SAMPLE_PNG_B64}"></body></html>"#
        );
        assert!(extract_html_data_image(&html).is_none());
    }
}
