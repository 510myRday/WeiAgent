//! Attachment queries borrow the JSON column and skip message text, reasoning,
//! tools and (for metadata queries) inline image bodies.
use std::collections::HashSet;

use rusqlite::{Connection, params};
use serde::Deserialize;
use uuid::Uuid;

use super::{
    Store,
    conversation_db::{ensure_conversation_exists, role_from_str},
    sql_util::text_column,
};
use crate::{
    domain::{ChatRole, ImageAttachment, ImageSource},
    error::AppResult,
};

#[derive(Deserialize)]
pub(crate) struct ImageSummary {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub path: Option<String>,
    pub url: Option<String>,
}

impl From<&ImageAttachment> for ImageSummary {
    fn from(image: &ImageAttachment) -> Self {
        let (path, url) = match &image.source {
            ImageSource::Local { path } => (Some(path.clone()), None),
            ImageSource::Url { url } => (None, Some(url.clone())),
            ImageSource::Base64 { .. } => (None, None),
        };
        Self {
            id: image.id.clone(),
            name: image.name.clone(),
            media_type: image.media_type.clone(),
            path,
            url,
        }
    }
}

pub(super) fn local_attachment_paths(
    conn: &Connection,
    id: Uuid,
    start: i64,
) -> AppResult<Vec<String>> {
    #[derive(Deserialize)]
    #[serde(tag = "source_type", rename_all = "snake_case")]
    enum Source {
        Local { path: String },
        Base64,
        Url,
    }
    let mut statement = conn.prepare_cached(
        "SELECT attachments_json FROM conversation_messages
         WHERE conversation_id = ?1 AND seq >= ?2 AND attachments_json <> '[]'",
    )?;
    let mut rows = statement.query(params![id.to_string(), start])?;
    let mut paths = Vec::new();
    while let Some(row) = rows.next()? {
        for source in serde_json::from_str::<Vec<Source>>(text_column(row, 0)?)? {
            if let Source::Local { path } = source {
                paths.push(path);
            }
        }
    }
    Ok(paths)
}

pub(super) const RECENT_IMAGES_SQL: &str = "SELECT attachments_json, role FROM conversation_messages
    WHERE conversation_id = ?1 AND attachments_json <> '[]' ORDER BY seq DESC";

impl Store {
    pub(crate) async fn recent_images(
        &self,
        id: Uuid,
        mut seen: HashSet<String>,
        limit: usize,
    ) -> AppResult<Vec<(ChatRole, ImageSummary)>> {
        if seen.len() >= limit {
            return Ok(Vec::new());
        }
        self.database
            .read(move |conn| {
                ensure_conversation_exists(conn, id)?;
                let mut statement = conn.prepare_cached(RECENT_IMAGES_SQL)?;
                let mut rows = statement.query([id.to_string()])?;
                let mut images = Vec::new();
                while let Some(row) = rows.next()? {
                    let role = role_from_str(text_column(row, 1)?)?;
                    let batch: Vec<ImageSummary> = serde_json::from_str(text_column(row, 0)?)?;
                    for image in batch.into_iter().rev() {
                        if seen.insert(image.id.clone()) {
                            images.push((role.clone(), image));
                            if seen.len() >= limit {
                                return Ok(images);
                            }
                        }
                    }
                }
                Ok(images)
            })
            .await
    }

    /// Keep duplicate name matches so the caller can reject ambiguous names.
    pub(crate) async fn matching_images(
        &self,
        id: Uuid,
        references: HashSet<String>,
    ) -> AppResult<Vec<ImageAttachment>> {
        if references.is_empty() {
            return Ok(Vec::new());
        }
        self.database
            .read(move |conn| {
                ensure_conversation_exists(conn, id)?;
                let mut statement = conn.prepare_cached(
                    "SELECT attachments_json,id FROM conversation_messages
                 WHERE conversation_id = ?1 AND attachments_json <> '[]' ORDER BY seq",
                )?;
                let mut rows = statement.query([id.to_string()])?;
                let mut images = Vec::new();
                while let Some(row) = rows.next()? {
                    let json = text_column(row, 0)?;
                    let metadata: Vec<ImageSummary> = serde_json::from_str(json)?;
                    if metadata.iter().any(|image| {
                        references.contains(&image.id) || references.contains(&image.name)
                    }) {
                        let batch =
                            super::image_blobs::read_images(conn, text_column(row, 1)?, json)?;
                        images.extend(batch.into_iter().filter(|image| {
                            references.contains(&image.id) || references.contains(&image.name)
                        }));
                    }
                }
                Ok(images)
            })
            .await
    }
}
