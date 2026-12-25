use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use uuid::Uuid;

use super::store::Store;
use crate::{
    domain::quick_notes::{NoteInput, QuickNote},
    error::{AppError, AppResult},
};

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(55,'quick_notes_v55',?1)",
        [super::sql_util::now_rfc3339()],
    )? > 0
    {
        tx.execute_batch(
            "CREATE TABLE quick_notes (
                id TEXT PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1
             );
             CREATE INDEX idx_quick_notes_recent ON quick_notes(updated_at DESC, id DESC);",
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn note(row: &Row<'_>) -> rusqlite::Result<QuickNote> {
    Ok(QuickNote {
        id: row.get(0)?,
        title: row.get(1)?,
        content: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        version: row.get(5)?,
    })
}

fn conflict() -> AppError {
    AppError::Conflict("note changed or deleted".into())
}

impl Store {
    pub async fn list_quick_notes(
        &self,
        search: String,
        offset: u32,
        limit: u32,
    ) -> AppResult<Vec<QuickNote>> {
        self.database
            .read(move |conn| {
                // Match literal text in the full note, returning only a card preview.
                let mut stmt = conn.prepare(
                    "SELECT id, title, substr(content, 1, 400), created_at, updated_at, version
                 FROM quick_notes WHERE ?1 = '' OR instr(lower(title), lower(?1)) > 0
                     OR instr(lower(content), lower(?1)) > 0
                 ORDER BY updated_at DESC, id DESC LIMIT ?2 OFFSET ?3",
                )?;
                let rows = stmt.query_map(params![search.trim(), limit, offset], note)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
            })
            .await
    }

    pub async fn quick_note(&self, id: Uuid) -> AppResult<QuickNote> {
        self.database.read(move |conn| {
            conn.query_row(
                "SELECT id, title, content, created_at, updated_at, version FROM quick_notes WHERE id=?1",
                [id.to_string()], note,
            ).optional()?.ok_or(AppError::NotFound)
        }).await
    }

    pub async fn create_quick_note(&self, input: NoteInput) -> AppResult<QuickNote> {
        let input = input.validate()?;
        self.database
            .call(move |conn| {
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
                Ok(conn.query_row(
                    "INSERT INTO quick_notes(id, title, content, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?4)
                 RETURNING id, title, content, created_at, updated_at, version",
                    params![Uuid::new_v4().to_string(), input.title, input.content, now],
                    note,
                )?)
            })
            .await
    }

    pub async fn update_quick_note(
        &self,
        id: Uuid,
        version: i64,
        input: NoteInput,
    ) -> AppResult<QuickNote> {
        let input = input.validate()?;
        self.database
            .call(move |conn| {
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
                conn.query_row(
                    "UPDATE quick_notes SET title=?3, content=?4, updated_at=?5, version=version+1
                 WHERE id=?1 AND version=?2
                 RETURNING id, title, content, created_at, updated_at, version",
                    params![id.to_string(), version, input.title, input.content, now],
                    note,
                )
                .optional()?
                .ok_or_else(conflict)
            })
            .await
    }

    pub async fn delete_quick_note(&self, id: Uuid, version: i64) -> AppResult<()> {
        self.database
            .call(move |conn| {
                if conn.execute(
                    "DELETE FROM quick_notes WHERE id=?1 AND version=?2",
                    params![id.to_string(), version],
                )? == 0
                {
                    return Err(conflict());
                }
                Ok(())
            })
            .await
    }
}
