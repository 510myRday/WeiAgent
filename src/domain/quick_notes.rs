use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

#[derive(Debug, Serialize)]
pub struct QuickNote {
    pub id: String,
    pub title: String,
    pub content: String,
    pub created_at: String,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
}

impl NoteInput {
    pub fn validate(mut self) -> AppResult<Self> {
        self.title = self.title.trim().to_owned();
        if self.title.is_empty() && self.content.trim().is_empty() {
            return Err(AppError::BadRequest(
                "a note needs a title or content".into(),
            ));
        }
        if self.title.chars().count() > 120 || self.content.chars().count() > 50000 {
            return Err(AppError::BadRequest("note exceeds the length limit".into()));
        }
        Ok(self)
    }
}
