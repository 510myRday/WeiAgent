//! Bounded image preparation shared by normal turns, history and guidance.
use std::{
    collections::VecDeque,
    io::{Cursor, Read},
    sync::{Arc, Mutex, OnceLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageReader, codecs::jpeg::JpegEncoder, imageops::FilterType};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::{
    domain::{ImageAttachment, ImageSource},
    error::{AppError, AppResult},
};

const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 32_000_000;
const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 1_500_000;
const MAX_DIMENSION: u32 = 1536;
const CACHE_BYTES: usize = 32 * 1024 * 1024;
const CACHE_ENTRIES: usize = 64;
static IMAGE_SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(Clone)]
struct NormalizedImage {
    media_type: String,
    data: Arc<str>,
}

#[derive(Default)]
struct ImageCache {
    entries: VecDeque<([u8; 32], NormalizedImage)>,
    bytes: usize,
}

impl ImageCache {
    fn get(&mut self, key: &[u8; 32]) -> Option<NormalizedImage> {
        let position = self
            .entries
            .iter()
            .position(|(candidate, _)| candidate == key)?;
        let entry = self.entries.remove(position)?;
        let image = entry.1.clone();
        self.entries.push_back(entry);
        Some(image)
    }

    fn insert(&mut self, key: [u8; 32], image: NormalizedImage) {
        if let Some(position) = self
            .entries
            .iter()
            .position(|(candidate, _)| *candidate == key)
            && let Some((_, old)) = self.entries.remove(position)
        {
            self.bytes -= old.data.len();
        }
        if image.data.len() > CACHE_BYTES {
            return;
        }
        while self.bytes + image.data.len() > CACHE_BYTES || self.entries.len() >= CACHE_ENTRIES {
            if let Some((_, old)) = self.entries.pop_front() {
                self.bytes -= old.data.len();
            } else {
                break;
            }
        }
        self.bytes += image.data.len();
        self.entries.push_back((key, image));
    }
}

fn cache() -> &'static Mutex<ImageCache> {
    static CACHE: OnceLock<Mutex<ImageCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ImageCache::default()))
}

pub(super) async fn agent_supports_image_input(
    state: &super::AppState,
    agent_id: uuid::Uuid,
    allow_tools: bool,
) -> AppResult<bool> {
    let agent = state.store.get_agent(agent_id).await?;
    let provider = state
        .store
        .get_model_provider(agent.model_provider_id)
        .await?;
    let multimodal = provider
        .model_configs
        .iter()
        .find(|config| config.model_id == agent.model_id)
        .is_some_and(|config| config.multimodal);
    if multimodal || !allow_tools {
        return Ok(multimodal);
    }
    let tools = state.store.read_agent_tools_config(agent.id).await?;
    Ok(tools.image_generation.enabled || tools.coding_agent.is_enabled())
}

/// Read only files already scoped by the caller. Preserve the original bytes
/// for user history and tool delegation, before model-specific compression.
pub(super) async fn read_local_image(path: &std::path::Path) -> AppResult<(String, ImageSource)> {
    use tokio::io::AsyncReadExt;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|error| invalid(&name, &format!("could not be read: {error}")))?;
    let mut bytes = Vec::new();
    file.take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(invalid(&name, "exceeds the input size limit"));
    }
    let media_type = crate::image_util::detect_image_media_type(&bytes)
        .ok_or_else(|| invalid(&name, "has an unsupported format"))?;
    Ok((
        media_type.to_string(),
        ImageSource::Base64 {
            data: STANDARD.encode(bytes),
        },
    ))
}

pub(super) async fn normalize(attachments: &mut [ImageAttachment]) -> AppResult<()> {
    for attachment in attachments {
        if matches!(attachment.source, ImageSource::Url { .. }) {
            continue;
        }
        let permit = IMAGE_SLOTS
            .acquire()
            .await
            .map_err(|error| AppError::Process(error.to_string()))?;
        let source = attachment.source.clone();
        let name = attachment.name.clone();
        let image = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            normalize_source(source, &name)
        })
        .await
        .map_err(|error| AppError::Process(error.to_string()))??;
        attachment.media_type = image.media_type;
        attachment.source = ImageSource::Base64 {
            data: image.data.to_string(),
        };
    }
    Ok(())
}

fn normalize_source(source: ImageSource, name: &str) -> AppResult<NormalizedImage> {
    let (key, bytes) = match source {
        ImageSource::Base64 { data } => {
            if data.len() > MAX_INPUT_BYTES.div_ceil(3) * 4 {
                return Err(invalid(name, "exceeds the input size limit"));
            }
            let key = image_cache_key(b"base64:", data.as_bytes());
            if let Some(image) = cache()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&key)
            {
                return Ok(image);
            }
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| invalid(name, "contains invalid Base64 data"))?;
            (key, bytes)
        }
        ImageSource::Local { path } => {
            let file = std::fs::File::open(path)
                .map_err(|error| invalid(name, &format!("could not be read: {error}")))?;
            let mut bytes = Vec::new();
            file.take(MAX_INPUT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            // Hash the bounded contents, rather than trusting path/mtime. File
            // replacements and edits must not reuse a stale normalization.
            let key = image_cache_key(b"local:", &bytes);
            if let Some(image) = cache()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&key)
            {
                return Ok(image);
            }
            (key, bytes)
        }
        ImageSource::Url { .. } => unreachable!("URLs are passed directly to the model"),
    };
    let image = compact(&bytes, name)?;
    cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, image.clone());
    Ok(image)
}

fn compact(bytes: &[u8], name: &str) -> AppResult<NormalizedImage> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(invalid(name, "exceeds the input size limit"));
    }
    let format =
        image::guess_format(bytes).map_err(|_| invalid(name, "has an invalid image format"))?;
    let media_type = crate::image_util::detect_image_media_type(bytes)
        .ok_or_else(|| invalid(name, "has an unsupported image format"))?;
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| invalid(name, "has invalid image dimensions"))?;
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_IMAGE_PIXELS {
        return Err(invalid(name, "exceeds the decoded pixel limit"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| invalid(name, "could not be decoded within the memory limit"))?;
    if bytes.len() <= MAX_OUTPUT_BYTES && width <= MAX_DIMENSION && height <= MAX_DIMENSION {
        return Ok(NormalizedImage {
            media_type: media_type.into(),
            data: STANDARD.encode(bytes).into(),
        });
    }
    let mut resized = image.thumbnail(MAX_DIMENSION, MAX_DIMENSION);
    loop {
        let mut encoded = Vec::new();
        JpegEncoder::new_with_quality(&mut encoded, 78)
            .encode_image(&resized)
            .map_err(|_| invalid(name, "could not be encoded"))?;
        if encoded.len() <= MAX_OUTPUT_BYTES {
            return Ok(NormalizedImage {
                media_type: "image/jpeg".into(),
                data: STANDARD.encode(encoded).into(),
            });
        }
        let next_width = (resized.width() * 3 / 4).max(1);
        let next_height = (resized.height() * 3 / 4).max(1);
        if next_width == resized.width() && next_height == resized.height() {
            return Err(invalid(name, "remains too large after optimization"));
        }
        resized = resized.resize(next_width, next_height, FilterType::Triangle);
    }
}

fn image_cache_key(kind: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(kind);
    hasher.update(bytes);
    hasher.finalize().into()
}

fn invalid(name: &str, message: &str) -> AppError {
    AppError::BadRequest(format!("image attachment {name} {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(red: u8) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([red, 0, 0, 255]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn repeated_image_reuses_cached_encoding_and_file_edits_invalidate_it() {
        let source = ImageSource::Base64 {
            data: STANDARD.encode(png(1)),
        };
        let first = normalize_source(source.clone(), "test").unwrap();
        let second = normalize_source(source, "test").unwrap();
        assert!(Arc::ptr_eq(&first.data, &second.data));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.png");
        std::fs::write(&path, png(1)).unwrap();
        let source = ImageSource::Local {
            path: path.to_string_lossy().into_owned(),
        };
        let first = normalize_source(source.clone(), "test").unwrap();
        std::fs::write(&path, png(2)).unwrap();
        let second = normalize_source(source, "test").unwrap();
        assert_ne!(first.data, second.data);
    }

    #[test]
    fn cache_eviction_obeys_its_byte_and_entry_limits() {
        let mut cache = ImageCache::default();
        for index in 0..100_u8 {
            cache.insert(
                [index; 32],
                NormalizedImage {
                    media_type: "image/png".into(),
                    data: "x".repeat(1024 * 1024).into(),
                },
            );
        }
        assert!(cache.bytes <= CACHE_BYTES);
        assert!(cache.entries.len() <= CACHE_ENTRIES);
        assert!(cache.get(&[0; 32]).is_none());
        assert!(cache.get(&[99; 32]).is_some());
    }

    #[test]
    fn a_cached_base64_image_cannot_make_a_plain_text_file_pass_validation() {
        let data = STANDARD.encode(png(3));
        normalize_source(ImageSource::Base64 { data: data.clone() }, "test").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("text.png");
        std::fs::write(&path, data).unwrap();
        assert!(
            normalize_source(
                ImageSource::Local {
                    path: path.to_string_lossy().into_owned()
                },
                "test"
            )
            .is_err()
        );
    }

    #[test]
    fn oversized_dimensions_are_rejected_before_decoding_pixels() {
        let mut bytes = png(1);
        bytes[16..20].copy_from_slice(&100_000_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&100_000_u32.to_be_bytes());
        let mut crc = !0_u32;
        for byte in &bytes[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320_u32 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
        let error = compact(&bytes, "bomb").err().unwrap().to_string();
        assert!(error.contains("pixel limit"), "{error}");
    }
}
