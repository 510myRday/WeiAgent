use std::{io::Cursor, path::PathBuf, time::Duration};

use crate::{
    app::AppState,
    error::{AppError, AppResult},
};
use axum::{
    body::Body,
    extract::{Query, State},
    http::{StatusCode, header},
    response::Response,
};
use serde::Deserialize;

const MAX_INLINE_ASSET_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LOCAL_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 50_000_000;
const MAX_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct LocalAssetQuery {
    path: String,
}

#[derive(Debug, Deserialize)]
pub struct RemoteAssetQuery {
    url: String,
    proxy_url: String,
}

pub async fn read_local_asset(
    State(state): State<AppState>,
    Query(query): Query<LocalAssetQuery>,
) -> AppResult<Response> {
    let skill_roots = state
        .skill_manager
        .settings(None)
        .await?
        .defaults
        .into_iter()
        .map(|skill| PathBuf::from(skill.root_dir))
        .collect::<Vec<_>>();
    let path = resolve_local_asset_path(
        &query.path,
        &state.store.terminal_workspace_dir,
        &skill_roots,
    )
    .await?;
    let metadata = tokio::fs::metadata(&path).await?;
    if !metadata.is_file() {
        return Err(AppError::NotFound);
    }
    if metadata.len() > MAX_INLINE_ASSET_BYTES {
        return Err(AppError::BadRequest(format!(
            "local image exceeds the {} MB inline display limit",
            MAX_INLINE_ASSET_BYTES / 1024 / 1024
        )));
    }

    // Bound the actual read too: the file can grow after metadata was read.
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(&path).await?;
    let mut bytes = Vec::new();
    file.take(MAX_INLINE_ASSET_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_INLINE_ASSET_BYTES {
        return Err(AppError::BadRequest(
            "local image exceeds the inline display limit".into(),
        ));
    }
    let (bytes, content_type) = tokio::task::spawn_blocking(move || {
        let content_type = validate_image_bytes(&path, &bytes)?;
        Ok::<_, AppError>((bytes, content_type))
    })
    .await
    .map_err(|error| AppError::Process(error.to_string()))??;
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CONTENT_DISPOSITION, "inline")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer");
    if content_type == "image/svg+xml" {
        // SVGs may be opened directly from the asset endpoint. Sandboxing the
        // response prevents embedded scripts while still rendering inside <img>.
        response = response.header(
            "content-security-policy",
            "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'",
        );
    }
    response
        .body(Body::from(bytes))
        .map_err(|error| AppError::Process(error.to_string()))
}

/// Download a non-image workspace/skill file referenced by a reply marker.
pub async fn download_local_file(
    State(state): State<AppState>,
    Query(query): Query<LocalAssetQuery>,
) -> AppResult<Response> {
    let skill_roots = state
        .skill_manager
        .settings(None)
        .await?
        .defaults
        .into_iter()
        .map(|skill| PathBuf::from(skill.root_dir))
        .collect::<Vec<_>>();
    let path = resolve_local_download_path(
        &query.path,
        &state.store.terminal_workspace_dir,
        &skill_roots,
    )
    .await?;
    let metadata = tokio::fs::metadata(&path).await?;
    if !metadata.is_file() {
        return Err(AppError::NotFound);
    }
    if metadata.len() > MAX_LOCAL_DOWNLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "local file exceeds the {} MB download limit",
            MAX_LOCAL_DOWNLOAD_BYTES / 1024 / 1024
        )));
    }

    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(&path).await?;
    let mut bytes = Vec::new();
    file.take(MAX_LOCAL_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_LOCAL_DOWNLOAD_BYTES {
        return Err(AppError::BadRequest(
            "local file exceeds the download limit".into(),
        ));
    }

    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("download");
    let content_type = mime_guess::from_path(&path)
        .first_raw()
        .unwrap_or("application/octet-stream");
    let disposition = format!(
        "attachment; filename=\"download\"; filename*=UTF-8''{}",
        urlencoding::encode(name)
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(bytes))
        .map_err(|error| AppError::Process(error.to_string()))
}

pub async fn read_remote_asset(
    State(state): State<AppState>,
    Query(query): Query<RemoteAssetQuery>,
) -> AppResult<Response> {
    let proxy_url = query.proxy_url.trim();
    if proxy_url.is_empty() {
        return Err(AppError::BadRequest(
            "remote Skill icon proxy is required".to_string(),
        ));
    }
    let proxy = state
        .store
        .list_ip_proxies()
        .await?
        .into_iter()
        .find(|proxy| proxy.url == proxy_url)
        .ok_or_else(|| AppError::BadRequest("selected Skill proxy was not found".to_string()))?;
    if !proxy.enabled || !matches!(proxy.status, crate::domain::IpProxyStatus::Available) {
        return Err(AppError::BadRequest(
            "selected Skill proxy is unavailable".to_string(),
        ));
    }
    let url =
        crate::llm::image::validate_remote_image_url(&query.url, Duration::from_secs(10)).await?;
    let client = crate::http_client::build_reqwest_client(
        crate::http_client::HttpClientConfig::new()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("WeiAgent Skill icon")
            .no_redirects()
            .no_system_proxy()
            .proxy_url(Some(proxy_url)),
    )
    .map_err(|error| AppError::Process(format!("failed to create Skill icon client: {error}")))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| AppError::Process(format!("failed to fetch Skill icon: {error}")))?;
    if !response.status().is_success() {
        return Err(AppError::Process(format!(
            "Skill icon source returned {}",
            response.status()
        )));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_INLINE_ASSET_BYTES)
    {
        return Err(AppError::BadRequest(
            "remote Skill icon exceeds the inline display limit".to_string(),
        ));
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| value.starts_with("image/"))
        .ok_or_else(|| AppError::BadRequest("remote Skill icon is not an image".to_string()))?
        .to_string();
    let bytes = crate::llm::http::read_response_body_limited_to(
        response,
        Duration::from_secs(20),
        MAX_INLINE_ASSET_BYTES as usize,
        "remote Skill icon",
    )
    .await?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CONTENT_DISPOSITION, "inline")
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .body(Body::from(bytes))
        .map_err(|error| AppError::Process(error.to_string()))
}

fn validate_image_bytes(path: &std::path::Path, bytes: &[u8]) -> AppResult<&'static str> {
    if path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
    {
        return if crate::image_util::detect_generated_image_media_type(bytes)
            == Some("image/svg+xml")
        {
            Ok("image/svg+xml")
        } else {
            Err(AppError::BadRequest(
                "local asset is not a valid SVG image".to_string(),
            ))
        };
    }
    let expected_format = allowed_image_format(path)?;
    let detected_format = image::guess_format(bytes)
        .map_err(|_| AppError::BadRequest("local asset is not a valid image".to_string()))?;
    if detected_format != expected_format {
        return Err(AppError::BadRequest(
            "local asset content does not match its file extension".to_string(),
        ));
    }
    let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), expected_format)
        .into_dimensions()
        .map_err(|_| {
            AppError::BadRequest("local asset image dimensions are invalid".to_string())
        })?;
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_IMAGE_PIXELS {
        return Err(AppError::BadRequest(
            "local asset dimensions are too large".to_string(),
        ));
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), expected_format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(MAX_DECODED_IMAGE_BYTES);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|_| AppError::BadRequest("local asset image decoding failed".to_string()))?;
    Ok(image_content_type(expected_format))
}

async fn resolve_local_asset_path(
    raw_path: &str,
    relative_root: &std::path::Path,
    skill_roots: &[PathBuf],
) -> AppResult<PathBuf> {
    let requested = path_from_local_source(raw_path)?;
    if requested.is_absolute() {
        return canonicalize_local_asset(&requested).await;
    }

    let workspace_path = relative_root.join(&requested);
    match canonicalize_local_asset(&workspace_path).await {
        Ok(resolved) => return Ok(resolved),
        Err(AppError::NotFound) => {}
        Err(error) => return Err(error),
    }

    // Markdown emitted by a Skill commonly uses paths such as `assets/chart.png`.
    // Resolve those relative to the installed Skill that owns the asset.
    for skill_root in skill_roots {
        let skill_path = skill_root.join(&requested);
        match canonicalize_local_asset(&skill_path).await {
            Ok(resolved) => return Ok(resolved),
            Err(AppError::NotFound) => {}
            Err(error) => return Err(error),
        }
    }

    // Legacy generated-image references can be stored relative to the process
    // working directory (for example `data/workspace/attachments/...` when dev
    // mode uses a relative data directory). Keep those historical records
    // displayable after workspace-relative and Skill-relative lookup misses.
    if let Ok(current_dir) = std::env::current_dir() {
        let current_path = current_dir.join(&requested);
        match canonicalize_local_asset(&current_path).await {
            Ok(resolved) => return Ok(resolved),
            Err(AppError::NotFound) => {}
            Err(error) => return Err(error),
        }
    }

    Err(AppError::NotFound)
}

async fn resolve_local_download_path(
    raw_path: &str,
    relative_root: &std::path::Path,
    skill_roots: &[PathBuf],
) -> AppResult<PathBuf> {
    let requested = path_from_local_source(raw_path)?;
    let mut roots = vec![relative_root.to_path_buf()];
    roots.extend(skill_roots.iter().cloned());
    let candidates = if requested.is_absolute() {
        vec![requested]
    } else {
        roots
            .iter()
            .map(|root| root.join(&requested))
            .collect::<Vec<_>>()
    };
    for candidate in candidates {
        let Ok(path) = tokio::fs::canonicalize(&candidate).await else {
            continue;
        };
        for root in &roots {
            let Ok(root) = tokio::fs::canonicalize(root).await else {
                continue;
            };
            if path.starts_with(root) {
                return Ok(path);
            }
        }
    }
    Err(AppError::NotFound)
}

async fn canonicalize_local_asset(path: &std::path::Path) -> AppResult<PathBuf> {
    tokio::fs::canonicalize(path)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => AppError::NotFound,
            _ => AppError::Storage(error),
        })
}

fn allowed_image_format(path: &std::path::Path) -> AppResult<image::ImageFormat> {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Ok(image::ImageFormat::Png),
        Some("jpg" | "jpeg") => Ok(image::ImageFormat::Jpeg),
        Some("webp") => Ok(image::ImageFormat::WebP),
        Some("gif") => Ok(image::ImageFormat::Gif),
        _ => Err(AppError::BadRequest(
            "local assets must be PNG, JPEG, WebP, GIF, or SVG".to_string(),
        )),
    }
}

fn image_content_type(format: image::ImageFormat) -> &'static str {
    match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::WebP => "image/webp",
        image::ImageFormat::Gif => "image/gif",
        _ => "application/octet-stream",
    }
}

fn path_from_local_source(raw_path: &str) -> AppResult<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "local image path cannot be empty".to_string(),
        ));
    }

    let path = if let Some(file_path) = trimmed.strip_prefix("file://") {
        file_uri_path(file_path)
    } else {
        trimmed.to_string()
    };
    let path = PathBuf::from(path);
    Ok(path)
}

fn file_uri_path(value: &str) -> String {
    #[cfg(windows)]
    {
        let normalized = value.replace('/', "\\");
        if normalized.starts_with('\\')
            && normalized
                .as_bytes()
                .get(1)
                .is_some_and(u8::is_ascii_alphabetic)
            && normalized.as_bytes().get(2) == Some(&b':')
        {
            return normalized[1..].to_string();
        }
        normalized
    }
    #[cfg(not(windows))]
    {
        if value.starts_with('/') {
            value.to_string()
        } else {
            format!("/{value}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[tokio::test]
    async fn resolves_an_absolute_local_image_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("attachments");
        tokio::fs::create_dir_all(&root).await.unwrap();
        let image = root.join("chart.png");
        let valid_png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .unwrap();
        tokio::fs::write(&image, valid_png).await.unwrap();

        let resolved =
            resolve_local_asset_path(image.to_string_lossy().as_ref(), directory.path(), &[])
                .await
                .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(image).await.unwrap());
    }

    #[tokio::test]
    async fn resolves_images_outside_the_attachment_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("attachments");
        tokio::fs::create_dir_all(&root).await.unwrap();
        let outside = directory.path().join("outside.png");
        tokio::fs::write(&outside, valid_png()).await.unwrap();

        let resolved =
            resolve_local_asset_path(outside.to_string_lossy().as_ref(), directory.path(), &[])
                .await
                .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(outside).await.unwrap());
    }

    #[test]
    fn accepts_svg_and_rejects_mismatched_or_invalid_image_content() {
        assert_eq!(
            validate_image_bytes(
                std::path::Path::new("generated.svg"),
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"
            )
            .unwrap(),
            "image/svg+xml"
        );
        assert!(matches!(
            validate_image_bytes(std::path::Path::new("image.svg"), b"<html></html>"),
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            validate_image_bytes(std::path::Path::new("image.jpg"), &valid_png()),
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            validate_image_bytes(std::path::Path::new("image.png"), b"\x89PNG"),
            Err(AppError::BadRequest(_))
        ));
    }

    fn valid_png() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .unwrap()
    }

    #[tokio::test]
    async fn resolves_a_relative_local_image_path_inside_the_attachment_directory() {
        let current_dir = std::env::current_dir().unwrap();
        let directory = tempfile::tempdir_in(&current_dir).unwrap();
        let root = directory.path().join("attachments");
        tokio::fs::create_dir_all(&root).await.unwrap();
        let image = root.join("chart.png");
        tokio::fs::write(&image, valid_png()).await.unwrap();
        let relative = image.strip_prefix(&current_dir).unwrap();

        let resolved =
            resolve_local_asset_path(relative.to_string_lossy().as_ref(), &current_dir, &[])
                .await
                .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(image).await.unwrap());
    }

    #[tokio::test]
    async fn resolves_legacy_relative_image_paths_from_the_process_directory() {
        let current_dir = std::env::current_dir().unwrap();
        let directory = tempfile::tempdir_in(&current_dir).unwrap();
        let workspace = directory.path().join("data").join("workspace");
        let image = workspace.join("attachments").join("legacy.png");
        tokio::fs::create_dir_all(image.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&image, valid_png()).await.unwrap();
        let relative = image.strip_prefix(&current_dir).unwrap();

        let resolved = resolve_local_asset_path(
            relative.to_string_lossy().as_ref(),
            &workspace,
            &[],
        )
        .await
        .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(image).await.unwrap());
    }

    #[tokio::test]
    async fn resolves_relative_workspace_image_paths_from_the_workspace_root() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let image = workspace.join("attachments").join("linuxdo.png");
        tokio::fs::create_dir_all(image.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&image, valid_png()).await.unwrap();

        let resolved = resolve_local_asset_path("attachments/linuxdo.png", &workspace, &[])
            .await
            .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(image).await.unwrap());
    }

    #[tokio::test]
    async fn resolves_relative_image_paths_from_an_installed_skill_root() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let skill_root = directory.path().join("skills").join("example-skill");
        let image = skill_root.join("assets").join("chart.png");
        tokio::fs::create_dir_all(image.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&image, valid_png()).await.unwrap();

        let resolved = resolve_local_asset_path(
            "assets/chart.png",
            &workspace,
            std::slice::from_ref(&skill_root),
        )
        .await
        .unwrap();

        assert_eq!(resolved, tokio::fs::canonicalize(image).await.unwrap());
    }
}
