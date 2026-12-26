use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

#[derive(Debug, Serialize)]
pub struct QuickNote {
    pub id: String,
    pub title: String,
    pub content: String,
    pub created_at: String,
    pub updated_at: String,
    pub version: i64,
    pub group_id: Option<String>,
}

#[derive(Serialize)]
pub struct MemoGroup {
    pub id: String,
    pub name: String,
    pub count: usize,
}

#[derive(Serialize)]
pub struct MemoGroups {
    pub groups: Vec<MemoGroup>,
    pub ungrouped: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInput {
    pub name: String,
}

impl GroupInput {
    pub fn validate(self) -> AppResult<String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 60 || name.contains(['\n', '\r']) {
            return Err(AppError::BadRequest("invalid memo group name".into()));
        }
        Ok(name.to_owned())
    }
}

// On edits an omitted group preserves membership, explicit null removes it.
fn membership<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Uuid>>, D::Error> {
    Option::deserialize(d).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, deserialize_with = "membership")]
    pub group_id: Option<Option<Uuid>>,
}

impl NoteInput {
    pub fn validate(mut self) -> AppResult<Self> {
        self.title = self.title.trim().to_owned();
        if self.title.is_empty() && self.content.trim().is_empty() {
            return Err(AppError::BadRequest(
                "a memo needs a title or content".into(),
            ));
        }
        Ok(self)
    }
}
