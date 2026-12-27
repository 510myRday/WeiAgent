//! Keep large inline images out of message rows. The message, its ordered
//! references and the binary bodies are written in the same SQLite transaction.
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Store, sql_util::now_rfc3339};
use crate::{
    domain::{ImageAttachment, ImageSource},
    error::{AppError, AppResult},
};

// Not in the base64 alphabet. A reference is always resolved through the
// owning message and ordinal, never through a client-provided digest.
const BODY_REFERENCE: &str = "@blob";
pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS image_blobs (
    digest BLOB PRIMARY KEY NOT NULL,
    body BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS message_image_refs (
    message_id TEXT NOT NULL REFERENCES conversation_messages(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL,
    digest BLOB NOT NULL REFERENCES image_blobs(digest),
    PRIMARY KEY(message_id, ordinal)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_conversation_attachments
    ON conversation_messages(conversation_id, seq) WHERE attachments_json <> '[]';
CREATE INDEX IF NOT EXISTS idx_message_image_digest ON message_image_refs(digest);
CREATE TRIGGER IF NOT EXISTS release_message_image AFTER DELETE ON message_image_refs
WHEN NOT EXISTS (SELECT 1 FROM message_image_refs WHERE digest=OLD.digest)
BEGIN
    DELETE FROM image_blobs WHERE digest=OLD.digest;
END;";

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(58,'message_image_blobs_v58',?1)",
        [now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) struct StoredImages {
    pub json: String,
    bodies: Vec<(usize, Vec<u8>)>,
}

impl StoredImages {
    pub fn prepare(images: &[ImageAttachment]) -> AppResult<Self> {
        let mut bodies = Vec::new();
        let mut metadata = Vec::with_capacity(images.len());
        for (ordinal, image) in images.iter().enumerate() {
            if let ImageSource::Base64 { data } = &image.source {
                if data == BODY_REFERENCE {
                    return Err(AppError::BadRequest("invalid image data".into()));
                }
                // Leave tiny and non-canonical legacy inputs untouched.
                if data.len() >= 4096
                    && let Ok(body) = STANDARD.decode(data)
                {
                    bodies.push((ordinal, body));
                    metadata.push(ImageAttachment {
                        id: image.id.clone(),
                        name: image.name.clone(),
                        media_type: image.media_type.clone(),
                        is_mask: image.is_mask,
                        source: ImageSource::Base64 {
                            data: BODY_REFERENCE.into(),
                        },
                    });
                    continue;
                }
            }
            metadata.push(image.clone());
        }
        Ok(Self {
            json: serde_json::to_string(&metadata)?,
            bodies,
        })
    }

    pub fn link(self, conn: &Connection, id: Uuid) -> AppResult<()> {
        for (ordinal, bytes) in self.bodies {
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            conn.prepare_cached(
                "INSERT INTO image_blobs(digest,body) VALUES(?1,?2) ON CONFLICT(digest) DO NOTHING",
            )?
            .execute(params![digest, bytes])?;
            conn.prepare_cached(
                "INSERT INTO message_image_refs(message_id,ordinal,digest) VALUES(?1,?2,?3)",
            )?
            .execute(params![id.to_string(), ordinal, digest])?;
        }
        Ok(())
    }
}

fn body(conn: &Connection, id: &str, ordinal: usize) -> AppResult<Vec<u8>> {
    Ok(conn
        .prepare_cached(
            "SELECT b.body FROM message_image_refs r JOIN image_blobs b ON b.digest=r.digest
         WHERE r.message_id=?1 AND r.ordinal=?2",
        )?
        .query_row(params![id, ordinal], |row| row.get(0))?)
}

pub(super) fn read_images(
    conn: &Connection,
    id: &str,
    json: &str,
) -> AppResult<Vec<ImageAttachment>> {
    let mut images: Vec<ImageAttachment> = serde_json::from_str(json)?;
    for (ordinal, image) in images.iter_mut().enumerate() {
        if let ImageSource::Base64 { data } = &mut image.source
            && data == BODY_REFERENCE
        {
            *data = STANDARD.encode(body(conn, id, ordinal)?);
        }
    }
    Ok(images)
}

pub(crate) fn tool_image_url(conversation: Uuid, id: Uuid, ordinal: usize) -> String {
    format!("/api/conversations/{conversation}/messages/{id}/images/{ordinal}")
}

// Skip deserializing even legacy inline bodies when the UI only needs metadata.
pub(super) fn tool_previews(
    conversation: Uuid,
    id: Uuid,
    json: &str,
) -> AppResult<Vec<ImageAttachment>> {
    #[derive(serde::Deserialize)]
    struct Preview {
        id: String,
        name: String,
        media_type: String,
        #[serde(default)]
        is_mask: bool,
        #[serde(flatten)]
        source: PreviewSource,
    }
    #[derive(serde::Deserialize)]
    #[serde(tag = "source_type", rename_all = "snake_case")]
    enum PreviewSource {
        Base64,
        Local { path: String },
        Url { url: String },
    }
    let images: Vec<Preview> = serde_json::from_str(json)?;
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(ordinal, image)| ImageAttachment {
            id: image.id,
            name: image.name,
            media_type: image.media_type,
            is_mask: image.is_mask,
            source: match image.source {
                PreviewSource::Base64 => ImageSource::Url {
                    url: tool_image_url(conversation, id, ordinal),
                },
                PreviewSource::Local { path } => ImageSource::Local { path },
                PreviewSource::Url { url } => ImageSource::Url { url },
            },
        })
        .collect())
}

impl Store {
    pub(crate) async fn tool_image(
        &self,
        conversation: Uuid,
        message: Uuid,
        ordinal: u32,
    ) -> AppResult<Vec<u8>> {
        self.database
            .read(move |conn| {
                let id = message.to_string();
                let mut stmt = conn.prepare_cached(
                    "SELECT attachments_json FROM conversation_messages
                 WHERE conversation_id=?1 AND id=?2 AND role='tool'",
                )?;
                let mut rows = stmt.query(params![conversation.to_string(), id])?;
                let row = rows.next()?.ok_or(AppError::NotFound)?;
                let json = super::sql_util::text_column(row, 0)?;
                // A legacy row can contain several large images. Borrow base64
                // directly from SQLite's text buffer and only decode the requested one.
                #[derive(serde::Deserialize)]
                #[serde(tag = "source_type", rename_all = "snake_case")]
                enum Source<'a> {
                    Base64 {
                        #[serde(borrow)]
                        data: std::borrow::Cow<'a, str>,
                    },
                    Local,
                    Url,
                }
                let images: Vec<Source<'_>> = serde_json::from_str(json)?;
                let ordinal = ordinal as usize;
                let Some(Source::Base64 { data }) = images.get(ordinal) else {
                    return Err(AppError::NotFound);
                };
                if data == BODY_REFERENCE {
                    body(conn, &id, ordinal)
                } else {
                    STANDARD
                        .decode(data.as_bytes())
                        .map_err(|_| AppError::BadRequest("invalid image data".into()))
                }
            })
            .await
    }
}
