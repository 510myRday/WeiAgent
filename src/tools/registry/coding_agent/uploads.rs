//! Only accept current user message references and confirmed workspace files.
//! Upload targets are scoped to the configured local T3 origin, without redirects.
use super::*;
use crate::{
    domain::{ImageSource, McpServer, McpTransport, coding_agent::CodingDelegation},
    storage::Store,
    tools::mcp::McpManager,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::Path;
use tokio::io::AsyncReadExt;

const MAX_FILE: u64 = 50 * 1024 * 1024;
const MAX_IMAGE: usize = 10 * 1024 * 1024;

fn bad(msg: &str) -> AppError {
    AppError::BadRequest(msg.into())
}

async fn bytes(root: &Path, path: &Path) -> AppResult<Vec<u8>> {
    let root = tokio::fs::canonicalize(root).await?;
    let path = tokio::fs::canonicalize(root.join(path)).await?;
    if !path.starts_with(&root) || !tokio::fs::metadata(&path).await?.is_file() {
        return Err(bad(
            "Attachment must be a regular file inside its allowed directory",
        ));
    }
    let mut out = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(MAX_FILE + 1)
        .read_to_end(&mut out)
        .await?;
    Ok(out)
}

fn destination(base: &str, reply: &Value) -> AppResult<reqwest::Url> {
    let invalid = || bad("Invalid local T3 upload target");
    let origin = reqwest::Url::parse(base).map_err(|_| invalid())?;
    let raw = reply["relativeUrl"]
        .as_str()
        .or(reply["uploadUrl"].as_str())
        .ok_or_else(invalid)?;
    let dest = origin.join(raw).map_err(|_| invalid())?;
    let token = dest
        .path()
        .strip_prefix("/api/attachments/upload/")
        .ok_or_else(invalid)?;
    if !matches!(origin.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
        || !matches!(origin.scheme(), "http" | "https")
        || dest.origin() != origin.origin()
        || !dest.username().is_empty()
        || dest.password().is_some()
        || token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(invalid());
    }
    Ok(dest)
}

pub(crate) async fn discard(manager: &McpManager, server_id: Uuid, items: &[Value]) {
    for item in items {
        let _ = call_t3_tool(
            manager,
            server_id,
            "t3_attachment_discard",
            json!({"attachmentId":item["id"]}),
        )
        .await;
    }
}

pub(crate) async fn prepare(
    store: &Store,
    manager: &McpManager,
    server: &McpServer,
    job: &CodingDelegation,
) -> AppResult<Vec<Value>> {
    let mut items = Vec::new();
    if let Err(err) = upload(store, manager, server, job, &mut items).await {
        discard(manager, server.id, &items).await;
        return Err(err);
    }
    Ok(items)
}

async fn upload(
    store: &Store,
    manager: &McpManager,
    server: &McpServer,
    job: &CodingDelegation,
    items: &mut Vec<Value>,
) -> AppResult<()> {
    let (McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. }) =
        &server.transport
    else {
        return Err(bad("T3 uploads need a local HTTP server"));
    };
    if job.attachments.len() > 8 {
        return Err(bad("T3 allows up to eight attachments"));
    }
    let images = if job.attachments.iter().any(|s| !s.starts_with("file:")) {
        store
            .delegation_attachments(job.conversation_id, job.message_id)
            .await?
    } else {
        vec![]
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| bad("Cannot create attachment client"))?;
    for reference in &job.attachments {
        let (name, mime, body) = if let Some(rel) = reference.strip_prefix("file:") {
            let path = Path::new(rel);
            if path.is_absolute()
                || path.components().any(|c| {
                    matches!(
                        c,
                        std::path::Component::ParentDir
                            | std::path::Component::Prefix(_)
                            | std::path::Component::RootDir
                    )
                })
            {
                return Err(bad("Use a relative workspace file name"));
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| bad("Missing file name"))?;
            (
                name.to_owned(),
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .to_string(),
                bytes(&store.terminal_workspace_dir, path).await?,
            )
        } else {
            let image = reference
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| images.get(i))
                .ok_or_else(|| bad("Invalid current message attachment number"))?;
            let body = match &image.source {
                ImageSource::Base64 { data } => STANDARD
                    .decode(data)
                    .map_err(|_| bad("Invalid attachment data"))?,
                ImageSource::Local { path } => {
                    bytes(&store.attachments_dir, Path::new(path)).await?
                }
                ImageSource::Url { .. } => {
                    return Err(bad("Attach local images instead of remote URLs"));
                }
            };
            (image.name.clone(), image.media_type.clone(), body)
        };
        let image = matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        );
        if body.is_empty()
            || body.len() as u64 > MAX_FILE
            || (image && body.len() > MAX_IMAGE)
            || name.is_empty()
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(bad("Invalid T3 attachment name or size"));
        }
        let mut meta = json!({"type":if image{"image"}else{"file"},"name":name,"mimeType":mime,"sizeBytes":body.len()});
        let reply = call_t3_tool(
            manager,
            server.id,
            "t3_attachment_prepare_upload",
            json!({"upload":meta}),
        )
        .await?;
        meta["id"] = json!(required_string(
            &reply,
            "attachmentId",
            "t3_attachment_prepare_upload"
        )?);
        items.push(meta);
        let dest = destination(url, &reply)?;
        let response = client
            .post(dest)
            .header(reqwest::header::CONTENT_TYPE, mime)
            .body(body)
            .send()
            .await
            .map_err(|_| bad("T3 attachment upload failed"))?;
        if !response.status().is_success() {
            return Err(bad("T3 rejected attachment upload"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_target_is_restricted_to_local_t3() {
        let base = "http://127.0.0.1:3773/mcp";
        assert!(
            destination(
                base,
                &json!({"relativeUrl":"/api/attachments/upload/abc.123"})
            )
            .is_ok()
        );
        for url in [
            "http://elsewhere.test/api/attachments/upload/id",
            "http://127.0.0.1:1234/api/attachments/upload/id",
            "/mcp",
            "/api/attachments/upload/../other",
        ] {
            assert!(destination(base, &json!({"uploadUrl":url})).is_err());
        }
    }
}
