use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{AgentTool, ToolExecutionContext, tool_definition};
use crate::{
    domain::{AgentToolsConfig, ImageAttachment, ImageSource, ToolResult},
    error::{AppError, AppResult},
    llm::{
        client::RequestOptions,
        image::{ImageGenerationRequest, ImageLogContext, ImageRequestOptions},
        types::ToolDefinition,
    },
};

pub(super) const GENERATE_IMAGE_TOOL_NAME: &str = "generate_image";
pub(super) const GENERATE_IMAGE_RUNTIME: &str = "builtin_generate_image";
const MAX_PROMPT_BYTES: usize = 100 * 1024;
const MAX_REFERENCE_IMAGES: usize = 8;
const MAX_REFERENCE_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_REFERENCE_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const MAX_GENERATED_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_GENERATED_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_REFERENCE_PATH_BYTES: usize = 4_096;

pub(super) struct GenerateImageTool;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerateImageArgs {
    prompt: String,
    #[serde(default)]
    reference_images: Vec<String>,
    #[serde(default)]
    mask_image: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    quality: Option<String>,
    #[serde(default)]
    n: Option<u32>,
}

#[async_trait]
impl AgentTool for GenerateImageTool {
    fn definition(&self, _config: &AgentToolsConfig) -> ToolDefinition {
        tool_definition(
            GENERATE_IMAGE_TOOL_NAME,
            "Generate or edit images with the image provider configured for this agent. Use reference_images for source images and mask_image for an optional PNG mask. Image references may be attachment IDs or names from this conversation, http(s) URLs, or paths inside the terminal workspace.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_PROMPT_BYTES,
                        "description": "Detailed image generation or editing instruction."
                    },
                    "reference_images": {
                        "type": "array",
                        "maxItems": MAX_REFERENCE_IMAGES,
                        "items": { "type": "string", "minLength": 1, "maxLength": MAX_REFERENCE_PATH_BYTES },
                        "description": "Optional source images by conversation attachment ID/name, URL, or workspace-local path."
                    },
                    "mask_image": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_REFERENCE_PATH_BYTES,
                        "description": "Optional PNG mask. Requires at least one reference image and matching dimensions."
                    },
                    "size": { "type": "string", "description": "Optional image size override." },
                    "quality": { "type": "string", "description": "Optional quality override." },
                    "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 10,
                        "description": "Optional image count override; otherwise uses the image model configuration."
                    }
                },
                "required": ["prompt"],
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.image_generation.enabled
            && config.image_generation.provider_id.is_some()
            && config.image_generation.model_id.is_some()
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> ToolResult {
        match execute_inner(arguments, &context).await {
            Ok(result) => result,
            Err(error) => ToolResult::Error {
                message: error.to_string(),
            },
        }
    }
}

async fn execute_inner(arguments: Value, context: &ToolExecutionContext) -> AppResult<ToolResult> {
    let config = &context.tools_config.image_generation;
    if !config.enabled {
        return Ok(ToolResult::Blocked {
            reason: "Image generation is disabled for this agent".to_string(),
            code: Some("ImageGenerationDisabled".to_string()),
            details: None,
        });
    }
    let provider_id = config.provider_id.ok_or_else(|| {
        AppError::BadRequest("image generation provider is not configured".to_string())
    })?;
    let model_id = config
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest("image generation model is not configured".to_string())
        })?
        .to_string();
    let args: GenerateImageArgs = serde_json::from_value(arguments).map_err(|error| {
        AppError::BadRequest(format!("Invalid generate_image arguments: {error}"))
    })?;
    let prompt = args.prompt.trim().to_string();
    if prompt.is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err(AppError::BadRequest(format!(
            "prompt must contain 1 to {MAX_PROMPT_BYTES} bytes"
        )));
    }
    if args.reference_images.len() > MAX_REFERENCE_IMAGES {
        return Err(AppError::BadRequest(format!(
            "reference_images may contain at most {MAX_REFERENCE_IMAGES} items"
        )));
    }
    if let Some(n) = args.n
        && !(1..=10).contains(&n)
    {
        return Err(AppError::BadRequest(
            "n must be between 1 and 10".to_string(),
        ));
    }

    let settings = context.store.read_settings().await?;
    let options = RequestOptions {
        timeout: Duration::from_secs(settings.request_timeout_seconds.max(1)),
        retry_attempts: settings.request_retry_attempts.max(1),
        thinking_level: None,
        on_retry: None,
        is_compaction: false,
    };
    let agent = context.store.get_agent(context.agent_id).await?;
    let provider = context.store.get_model_provider(provider_id).await?;
    if provider.provider_type != crate::domain::ProviderType::OpenAiImages {
        return Err(AppError::BadRequest(
            "the configured image generation provider is not an OpenAI Images provider".to_string(),
        ));
    }
    if !provider.models.iter().any(|model| model == &model_id) {
        return Err(AppError::BadRequest(
            "the configured image generation model no longer exists on the provider".to_string(),
        ));
    }

    let requested = args
        .reference_images
        .iter()
        .chain(args.mask_image.iter())
        .map(|raw| clean_reference(raw).to_owned())
        .collect();
    let available = context
        .store
        .matching_images(context.conversation_id, requested)
        .await?;
    let roots = if args.reference_images.is_empty() && args.mask_image.is_none() {
        Vec::new()
    } else {
        reference_roots(context).await?
    };

    let mut references =
        Vec::with_capacity(args.reference_images.len() + usize::from(args.mask_image.is_some()));
    let mut seen = std::collections::HashSet::new();
    let mut total_bytes = 0_usize;
    for raw in &args.reference_images {
        let attachment = resolve_reference(raw, &available, &roots, options.timeout).await?;
        let key = reference_key(&attachment);
        if !seen.insert(key) {
            continue;
        }
        let attachment = materialize_reference(attachment, &mut total_bytes).await?;
        references.push(attachment);
    }
    if let Some(raw) = args.mask_image.as_deref() {
        let mut mask = resolve_reference(raw, &available, &roots, options.timeout).await?;
        if references
            .iter()
            .any(|image| reference_key(image) == reference_key(&mask))
        {
            return Err(AppError::BadRequest(
                "mask_image cannot also appear in reference_images".to_string(),
            ));
        }
        mask.is_mask = true;
        let mask = materialize_reference(mask, &mut total_bytes).await?;
        if mask.media_type != "image/png" {
            return Err(AppError::BadRequest(
                "mask_image must be a PNG image".to_string(),
            ));
        }
        references.push(mask);
    }
    drop(available);
    if references.len() > MAX_REFERENCE_IMAGES + 1 {
        return Err(AppError::BadRequest(format!(
            "at most {MAX_REFERENCE_IMAGES} reference images plus one mask are supported"
        )));
    }

    let mut image_options = provider
        .model_configs
        .iter()
        .find(|config| config.model_id == model_id)
        .and_then(|config| config.image_options.as_ref())
        .map(ImageRequestOptions::from)
        .unwrap_or_default();
    apply_image_argument_overrides(&mut image_options, &args);

    let image_client = context.llm_registry.image_client_for(&provider)?;
    let generated = image_client
        .generate(ImageGenerationRequest {
            provider: provider.clone(),
            model: model_id.clone(),
            prompt,
            references,
            options,
            image_options,
            log_context: Some(ImageLogContext {
                agent_name: agent.name,
                agent_id: Some(agent.id.to_string()),
                conversation_id: Some(context.conversation_id.to_string()),
                model_id: model_id.clone(),
                provider_name: provider.name.clone(),
            }),
        })
        .await?;
    if let Some(usage) = generated.usage.as_ref() {
        tracing::info!(
            agent_id = %agent.id,
            conversation_id = %context.conversation_id,
            model_id = %model_id,
            input_tokens = usage.input_tokens,
            output_tokens = usage.output_tokens,
            total_tokens = usage.total_tokens(),
            "image generation completed"
        );
    }

    let mut total_generated = 0_usize;
    for image in &generated.images {
        if image.bytes.len() > MAX_GENERATED_IMAGE_BYTES {
            return Err(AppError::Llm(format!(
                "generated image exceeds {MAX_GENERATED_IMAGE_BYTES} bytes"
            )));
        }
        total_generated = total_generated.saturating_add(image.bytes.len());
    }
    if total_generated > MAX_GENERATED_TOTAL_BYTES {
        return Err(AppError::Llm(format!(
            "generated images exceed {MAX_GENERATED_TOTAL_BYTES} total bytes"
        )));
    }

    let generated_dir = context
        .store
        .attachments_dir
        .join("generated")
        .join(context.conversation_id.to_string());
    tokio::fs::create_dir_all(&generated_dir).await?;
    let mut attachments = Vec::with_capacity(generated.images.len());
    let mut written = Vec::with_capacity(generated.images.len());
    for image in generated.images {
        let id = Uuid::new_v4().to_string();
        let extension = extension_for_media_type(&image.media_type);
        let path = generated_dir.join(format!("{id}.{extension}"));
        if let Err(error) = crate::fsutil::write_atomic(&path, &image.bytes).await {
            cleanup_paths(&written).await;
            return Err(error);
        }
        written.push(path.clone());
        attachments.push(ImageAttachment {
            name: format!("generated-{id}.{extension}"),
            id,
            media_type: image.media_type,
            is_mask: false,
            source: ImageSource::Local {
                path: path.to_string_lossy().into_owned(),
            },
        });
    }
    let count = attachments.len();
    let images = serde_json::to_value(&attachments)?;
    Ok(ToolResult::Completed {
        stdout: format!("图片生成成功：已生成 {count} 张图片。生成结果已附加到本次工具调用。"),
        stderr: String::new(),
        exit_code: 0,
        duration_ms: 0,
        runtime: Some(GENERATE_IMAGE_RUNTIME.to_string()),
        cwd: None,
        output_cursor: 0,
        structured_content: Some(serde_json::json!({"images": images})),
        is_error: false,
    })
}

fn apply_image_argument_overrides(
    image_options: &mut ImageRequestOptions,
    args: &GenerateImageArgs,
) {
    if let Some(size) = args
        .size
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        image_options.size = Some(size.to_string());
    }
    if let Some(quality) = args
        .quality
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        image_options.quality = Some(quality.to_string());
    }
    if args.n.is_some() {
        image_options.n = args.n;
    }
}

async fn reference_roots(context: &ToolExecutionContext) -> AppResult<Vec<PathBuf>> {
    let workspace = tokio::fs::canonicalize(&context.store.terminal_workspace_dir)
        .await
        .map_err(|error| {
            AppError::BadRequest(format!(
                "could not resolve the terminal workspace for image references: {error}"
            ))
        })?;
    let mut roots = vec![workspace];
    for root in &context.tools_config.terminal.allowed_cwd_roots {
        match tokio::fs::canonicalize(root).await {
            Ok(canonical) => roots.push(canonical),
            Err(error) => {
                tracing::warn!(
                    root = %root,
                    %error,
                    "skipping an unavailable terminal root for image references"
                );
            }
        }
    }
    Ok(roots)
}

fn clean_reference(raw: &str) -> &str {
    raw.trim()
        .trim_matches(|ch| ch == '`' || ch == '"' || ch == '\'')
        .trim()
}

async fn resolve_reference(
    raw: &str,
    available: &[ImageAttachment],
    roots: &[PathBuf],
    timeout: Duration,
) -> AppResult<ImageAttachment> {
    let value = clean_reference(raw);
    if value.is_empty() || value.len() > MAX_REFERENCE_PATH_BYTES {
        return Err(AppError::BadRequest(format!(
            "image reference must contain 1 to {MAX_REFERENCE_PATH_BYTES} bytes"
        )));
    }
    if let Some(attachment) = available.iter().find(|attachment| attachment.id == value) {
        return Ok(attachment.clone());
    }
    let name_matches = available
        .iter()
        .filter(|attachment| attachment.name == value)
        .collect::<Vec<_>>();
    match name_matches.as_slice() {
        [attachment] => return Ok((*attachment).clone()),
        [] => {}
        _ => {
            return Err(AppError::BadRequest(format!(
                "image name {value:?} is ambiguous; pass its attachment ID instead"
            )));
        }
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        crate::llm::image::validate_remote_image_url(value, timeout).await?;
        return Ok(ImageAttachment {
            id: Uuid::new_v4().to_string(),
            name: value
                .split('/')
                .next_back()
                .filter(|name| !name.is_empty())
                .unwrap_or("image")
                .to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: ImageSource::Url {
                url: value.to_string(),
            },
        });
    }

    let raw_path = Path::new(value);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        roots[0].join(raw_path)
    };
    let canonical = tokio::fs::canonicalize(&candidate).await.map_err(|error| {
        AppError::BadRequest(format!(
            "image file not found: {value}; pass a conversation attachment ID/name, URL, or workspace path ({error})"
        ))
    })?;
    if !roots
        .iter()
        .any(|root| crate::fsutil::path_is_within(&canonical, root))
    {
        return Err(AppError::BadRequest(
            "local image references must be inside the terminal workspace or an allowed cwd root"
                .to_string(),
        ));
    }
    let metadata = tokio::fs::metadata(&canonical).await?;
    if !metadata.is_file() || metadata.len() > MAX_REFERENCE_IMAGE_BYTES as u64 {
        return Err(AppError::BadRequest(
            "image reference must be a file no larger than 10 MB".to_string(),
        ));
    }
    let bytes = tokio::fs::read(&canonical).await?;
    let media_type = crate::image_util::detect_image_media_type(&bytes).ok_or_else(|| {
        AppError::BadRequest(format!(
            "unsupported image type for {value}; expected PNG, JPEG, WebP, or GIF"
        ))
    })?;
    Ok(ImageAttachment {
        id: Uuid::new_v4().to_string(),
        name: canonical
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_string(),
        media_type: media_type.to_string(),
        is_mask: false,
        source: ImageSource::Local {
            path: canonical.to_string_lossy().into_owned(),
        },
    })
}

async fn materialize_reference(
    mut attachment: ImageAttachment,
    total_bytes: &mut usize,
) -> AppResult<ImageAttachment> {
    if !matches!(
        attachment.media_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(AppError::BadRequest(format!(
            "unsupported reference image type {}",
            attachment.media_type
        )));
    }
    if let ImageSource::Local { path } = &attachment.source {
        let bytes = tokio::fs::read(path).await.map_err(|error| {
            AppError::BadRequest(format!("could not read reference image {path}: {error}"))
        })?;
        if bytes.len() > MAX_REFERENCE_IMAGE_BYTES {
            return Err(AppError::BadRequest(
                "a reference image exceeds 10 MB".to_string(),
            ));
        }
        *total_bytes = total_bytes.saturating_add(bytes.len());
        if *total_bytes > MAX_REFERENCE_TOTAL_BYTES {
            return Err(AppError::BadRequest(
                "reference images exceed the 32 MB total limit".to_string(),
            ));
        }
        attachment.media_type = crate::image_util::detect_image_media_type(&bytes)
            .ok_or_else(|| {
                AppError::BadRequest("reference image has an unsupported format".to_string())
            })?
            .to_string();
        attachment.source = ImageSource::Base64 {
            data: STANDARD.encode(bytes),
        };
    } else if let ImageSource::Base64 { data } = &attachment.source {
        let decoded = STANDARD.decode(data).map_err(|_| {
            AppError::BadRequest("reference image contains invalid Base64 data".to_string())
        })?;
        if decoded.len() > MAX_REFERENCE_IMAGE_BYTES {
            return Err(AppError::BadRequest(
                "a reference image exceeds 10 MB".to_string(),
            ));
        }
        *total_bytes = total_bytes.saturating_add(decoded.len());
        if *total_bytes > MAX_REFERENCE_TOTAL_BYTES {
            return Err(AppError::BadRequest(
                "reference images exceed the 32 MB total limit".to_string(),
            ));
        }
        attachment.media_type = crate::image_util::detect_image_media_type(&decoded)
            .ok_or_else(|| {
                AppError::BadRequest("reference image has an unsupported format".to_string())
            })?
            .to_string();
    }
    Ok(attachment)
}

fn reference_key(attachment: &ImageAttachment) -> String {
    match &attachment.source {
        ImageSource::Base64 { data } => format!("base64:{data}"),
        ImageSource::Url { url } => format!("url:{url}"),
        ImageSource::Local { path } => format!("local:{path}"),
    }
}

fn extension_for_media_type(media_type: &str) -> &'static str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

async fn cleanup_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = tokio::fs::remove_file(path).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::*;
    use crate::{
        domain::{
            CreateAgentRequest, CreateConversationRequest, CreateModelProviderRequest,
            ImageModelConfig, ImageSource, ModelConfig, ProviderType,
        },
        llm::image::{GeneratedImage, GeneratedImages, ImageClient},
        llm::registry::LlmRegistry,
        storage::Store,
        tools::approval::ApprovalManager,
        tools::terminal::TerminalManager,
    };

    struct CapturingImageClient {
        requests: Mutex<Vec<ImageGenerationRequest>>,
        bytes: Vec<u8>,
    }

    #[async_trait]
    impl ImageClient for CapturingImageClient {
        async fn generate(&self, request: ImageGenerationRequest) -> AppResult<GeneratedImages> {
            self.requests.lock().unwrap().push(request);
            Ok(GeneratedImages {
                images: vec![GeneratedImage {
                    bytes: self.bytes.clone(),
                    media_type: "image/png".to_string(),
                }],
                usage: None,
            })
        }

        async fn list_models(
            &self,
            _provider: &crate::domain::ModelProvider,
        ) -> AppResult<Vec<String>> {
            Ok(vec!["image-model".to_string()])
        }
    }

    struct ImageRegistry {
        client: Arc<CapturingImageClient>,
    }

    impl LlmRegistry for ImageRegistry {
        fn client_for(
            &self,
            _provider: &crate::domain::ModelProvider,
        ) -> AppResult<crate::llm::client::DynChatClient> {
            Err(AppError::BadRequest(
                "chat client is not used in this test".to_string(),
            ))
        }

        fn image_client_for(
            &self,
            _provider: &crate::domain::ModelProvider,
        ) -> AppResult<crate::llm::image::DynImageClient> {
            Ok(self.client.clone())
        }
    }

    fn png_bytes() -> Vec<u8> {
        let image = ::image::RgbaImage::from_pixel(1, 1, ::image::Rgba([0, 128, 255, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, ::image::ImageFormat::Png)
            .expect("test PNG should encode");
        bytes.into_inner()
    }

    fn attachment(id: &str, name: &str, media_type: &str) -> ImageAttachment {
        ImageAttachment {
            id: id.to_string(),
            name: name.to_string(),
            media_type: media_type.to_string(),
            is_mask: false,
            source: ImageSource::Base64 {
                data: STANDARD.encode(png_bytes()),
            },
        }
    }

    #[test]
    fn argument_overrides_apply_only_to_the_three_tool_parameters() {
        let mut options = ImageRequestOptions {
            size: Some("1024x1024".to_string()),
            quality: Some("low".to_string()),
            n: Some(1),
            output_format: Some("webp".to_string()),
            moderation: Some("auto".to_string()),
            ..ImageRequestOptions::default()
        };
        let args: GenerateImageArgs = serde_json::from_value(serde_json::json!({
            "prompt": "edit the poster",
            "size": " 1536x1024 ",
            "quality": "high",
            "n": 4
        }))
        .unwrap();

        apply_image_argument_overrides(&mut options, &args);

        assert_eq!(options.size.as_deref(), Some("1536x1024"));
        assert_eq!(options.quality.as_deref(), Some("high"));
        assert_eq!(options.n, Some(4));
        assert_eq!(options.output_format.as_deref(), Some("webp"));
        assert_eq!(options.moderation.as_deref(), Some("auto"));
    }

    #[tokio::test]
    async fn references_resolve_by_id_then_unique_name_and_reject_ambiguous_names() {
        let available = vec![
            attachment("first-id", "shared.png", "image/png"),
            attachment("second-id", "shared.png", "image/png"),
            attachment("unique-id", "unique.png", "image/png"),
        ];
        let roots = vec![std::env::temp_dir()];

        let by_id = resolve_reference("second-id", &available, &roots, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(by_id.id, "second-id");

        let by_name = resolve_reference("unique.png", &available, &roots, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(by_name.id, "unique-id");

        let error = resolve_reference("shared.png", &available, &roots, Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("ambiguous"));
    }

    #[tokio::test]
    async fn local_references_stay_inside_the_configured_roots() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let inside_path = root.path().join("poster.png");
        let outside_path = outside.path().join("secret.png");
        tokio::fs::write(&inside_path, png_bytes()).await.unwrap();
        tokio::fs::write(&outside_path, png_bytes()).await.unwrap();
        let roots = vec![tokio::fs::canonicalize(root.path()).await.unwrap()];

        let resolved = resolve_reference("poster.png", &[], &roots, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(resolved.media_type, "image/png");
        assert!(matches!(resolved.source, ImageSource::Local { .. }));

        let error = resolve_reference(
            outside_path.to_str().unwrap(),
            &[],
            &roots,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("inside the terminal workspace"));
    }

    #[tokio::test]
    async fn local_and_base64_references_are_materialized_for_the_image_client() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("poster.png");
        tokio::fs::write(&path, png_bytes()).await.unwrap();
        let local = ImageAttachment {
            id: "local-id".to_string(),
            name: "poster.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: ImageSource::Local {
                path: path.to_string_lossy().into_owned(),
            },
        };
        let mut total = 0;
        let materialized = materialize_reference(local, &mut total).await.unwrap();
        assert!(matches!(materialized.source, ImageSource::Base64 { .. }));
        assert_eq!(materialized.media_type, "image/png");
        assert!(total > 0);

        let base64 = attachment("encoded-id", "encoded.png", "image/png");
        let mut total = 0;
        let materialized = materialize_reference(base64, &mut total).await.unwrap();
        assert!(matches!(materialized.source, ImageSource::Base64 { .. }));
        assert!(total > 0);
    }

    #[tokio::test]
    async fn materialization_rejects_unsupported_image_formats() {
        let mut total = 0;
        let error =
            materialize_reference(attachment("tiff-id", "scan.tiff", "image/tiff"), &mut total)
                .await
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported reference image type")
        );
    }

    #[tokio::test]
    async fn executes_generation_with_inherited_and_overridden_options() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(root.path()).await.unwrap());
        let chat_provider = store
            .create_model_provider(crate::test_support::provider_request("Chat", "chat-model"))
            .await
            .unwrap();
        let agent = store
            .create_agent(CreateAgentRequest {
                name: "Image-capable chat agent".to_string(),
                description: "Generates images through tools.".to_string(),
                model_provider_id: chat_provider.id,
                model_id: "chat-model".to_string(),
                avatar_icon: None,
                avatar_color: None,
            })
            .await
            .unwrap();
        let conversation = store
            .create_conversation(
                agent.id,
                CreateConversationRequest {
                    title: Some("Image tool".to_string()),
                },
            )
            .await
            .unwrap();
        let image_provider = store
            .create_model_provider(CreateModelProviderRequest {
                provider_type: ProviderType::OpenAiImages,
                name: "Images".to_string(),
                base_url: "https://example.test/v1".to_string(),
                api_keys: vec!["sk-image".to_string()],
                api_key_labels: vec![],
                key_strategy: Default::default(),
                models: vec!["image-model".to_string()],
                model_configs: vec![ModelConfig {
                    model_id: "image-model".to_string(),
                    multimodal: false,
                    thinking: false,
                    context_size: 128_000,
                    input_price: None,
                    output_price: None,
                    cache_write_price: None,
                    cache_read_price: None,
                    image_options: Some(ImageModelConfig {
                        size: Some("1024x1024".to_string()),
                        quality: Some("low".to_string()),
                        n: Some(1),
                        output_format: Some("webp".to_string()),
                        moderation: Some("auto".to_string()),
                        ..ImageModelConfig::default()
                    }),
                }],
                extra_body: serde_json::Value::Null,
                prompt_cache: Default::default(),
                cache_capabilities: None,
                proxy_url: None,
                image_generation_url: None,
                image_edit_url: None,
            })
            .await
            .unwrap();
        let mut tools_config = store.read_agent_tools_config(agent.id).await.unwrap();
        tools_config.image_generation = crate::domain::ImageGenerationToolConfig {
            enabled: true,
            provider_id: Some(image_provider.id),
            model_id: Some("image-model".to_string()),
        };
        store
            .update_agent_tools_config(agent.id, tools_config.clone())
            .await
            .unwrap();

        let expected_bytes = png_bytes();
        tokio::fs::write(
            store.terminal_workspace_dir.join("source-poster.png"),
            &expected_bytes,
        )
        .await
        .unwrap();
        let client = Arc::new(CapturingImageClient {
            requests: Mutex::new(Vec::new()),
            bytes: expected_bytes.clone(),
        });
        let context = ToolExecutionContext {
            coding_message_id: None,
            agent_id: agent.id,
            conversation_id: conversation.id,
            call_id: "generate-image-call".to_string(),
            tools_config: tools_config.clone(),
            store: store.clone(),
            terminal_manager: TerminalManager::new_for_tests(),
            approval_manager: Arc::new(ApprovalManager::new()),
            event_sender: None,
            web_search_provenance: Default::default(),
            supports_multimodal: false,
            llm_registry: Arc::new(ImageRegistry {
                client: client.clone(),
            }),
            mcp_manager: Arc::new(crate::tools::mcp::McpManager::new_for_tests(store.clone())),
        };

        let result = GenerateImageTool
            .execute(
                serde_json::json!({
                    "prompt": "A calm lake at sunrise",
                    "reference_images": ["source-poster.png"],
                    "size": "1536x1024",
                    "quality": "high",
                    "n": 2
                }),
                context,
            )
            .await;

        let ToolResult::Completed {
            structured_content: Some(value),
            runtime,
            stdout,
            ..
        } = result
        else {
            panic!("generate_image should complete: {result:?}");
        };
        assert_eq!(runtime.as_deref(), Some(GENERATE_IMAGE_RUNTIME));
        assert!(stdout.contains("1 张图片"));
        let images: Vec<ImageAttachment> = serde_json::from_value(value["images"].clone()).unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].name.starts_with("generated-"));
        let ImageSource::Local { path } = &images[0].source else {
            panic!("generated image should use a local attachment");
        };
        assert_eq!(tokio::fs::read(path).await.unwrap(), expected_bytes);
        assert!(
            Path::new(path).starts_with(
                store
                    .attachments_dir
                    .join("generated")
                    .join(conversation.id.to_string())
            )
        );

        let request = client.requests.lock().unwrap().pop().unwrap();
        assert_eq!(request.prompt, "A calm lake at sunrise");
        assert_eq!(request.model, "image-model");
        assert_eq!(request.image_options.size.as_deref(), Some("1536x1024"));
        assert_eq!(request.image_options.quality.as_deref(), Some("high"));
        assert_eq!(request.image_options.n, Some(2));
        assert_eq!(request.image_options.output_format.as_deref(), Some("webp"));
        assert_eq!(request.image_options.moderation.as_deref(), Some("auto"));
        assert_eq!(request.references.len(), 1);
        assert_eq!(request.references[0].media_type, "image/png");
        assert!(matches!(
            request.references[0].source,
            ImageSource::Base64 { .. }
        ));
    }
}
