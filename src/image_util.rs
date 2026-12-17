pub fn detect_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if let Ok(format) = image::guess_format(bytes) {
        return match format {
            image::ImageFormat::Png => Some("image/png"),
            image::ImageFormat::Jpeg => Some("image/jpeg"),
            image::ImageFormat::WebP => Some("image/webp"),
            image::ImageFormat::Gif => Some("image/gif"),
            _ => None,
        };
    }
    None
}

/// Generated image responses from the OpenAI Images API may contain SVG markup.
/// Keep this separate from general attachment detection because SVG cannot be sent
/// back to chat models or image edit endpoints as raster input.
pub fn detect_generated_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    detect_image_media_type(bytes).or_else(|| looks_like_svg(bytes).then_some("image/svg+xml"))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    const MAX_SVG_DETECTION_BYTES: usize = 4096;
    let prefix = &bytes[..bytes.len().min(MAX_SVG_DETECTION_BYTES)];
    let normalized = String::from_utf8_lossy(prefix)
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    normalized.starts_with("<svg")
        || (normalized.starts_with("<?xml") && normalized.contains("<svg"))
}

#[cfg(test)]
mod tests {
    use super::{detect_generated_image_media_type, detect_image_media_type};

    #[test]
    fn detects_svg_markup_with_optional_xml_declaration() {
        assert_eq!(
            detect_generated_image_media_type(
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"
            ),
            Some("image/svg+xml")
        );
        assert_eq!(
            detect_generated_image_media_type(b"<?xml version=\"1.0\"?>\n<svg></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(detect_generated_image_media_type(b"<html></html>"), None);
        assert_eq!(
            detect_image_media_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            None
        );
    }
}
