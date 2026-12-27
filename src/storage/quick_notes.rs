use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use uuid::Uuid;

use super::store::Store;
use crate::{
    domain::quick_notes::{GroupInput, MemoGroup, MemoGroups, NoteInput, QuickNote},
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
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(56,'grouped_memos_v56',?1)",
        [super::sql_util::now_rfc3339()],
    )? > 0
    {
        // Preserve the original UUIDs, source references and any execution history
        // left from tasks converted to to-dos. Never migrate active schedules.
        tx.execute_batch(
            "CREATE TABLE memo_groups (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL UNIQUE COLLATE NOCASE
             );
             ALTER TABLE quick_notes ADD COLUMN group_id TEXT REFERENCES memo_groups(id) ON DELETE SET NULL;
             CREATE INDEX idx_memos_group ON quick_notes(group_id, updated_at DESC, id DESC);
             CREATE TABLE memo_origins (
                memo_id TEXT PRIMARY KEY REFERENCES quick_notes(id) ON DELETE CASCADE,
                seq INTEGER NOT NULL, source TEXT NOT NULL, conversation_id TEXT, channel_id TEXT
             );
             UPDATE assistant_tasks SET kind='scheduled' WHERE kind='todo'
                AND EXISTS (SELECT 1 FROM assistant_task_schedules WHERE task_id=assistant_tasks.id);
             INSERT INTO quick_notes(id,title,content,created_at,updated_at)
                SELECT id,title,CASE WHEN default_instruction='' THEN notes
                        WHEN notes='' THEN default_instruction
                        ELSE notes || char(10,10) || default_instruction END,created_at,updated_at
                FROM assistant_tasks WHERE kind='todo';
             INSERT INTO memo_origins SELECT id,seq,source,source_conversation_id,source_channel_id
                FROM assistant_tasks WHERE kind='todo';
             CREATE TABLE memo_legacy_runs AS SELECT * FROM assistant_task_runs
                WHERE task_id IN (SELECT memo_id FROM memo_origins);
             CREATE INDEX idx_memo_legacy_runs ON memo_legacy_runs(task_id);
             CREATE TRIGGER remove_memo_legacy_runs AFTER DELETE ON memo_origins
                BEGIN DELETE FROM memo_legacy_runs WHERE task_id=OLD.memo_id; END;
             DELETE FROM assistant_tasks WHERE kind='todo';"
        )?;
    }
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(57,'memo_group_order_v57',?1)",
        [super::sql_util::now_rfc3339()],
    )? > 0
    {
        tx.execute_batch(
            "ALTER TABLE memo_groups ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
             WITH ranked AS (
                 SELECT id, ROW_NUMBER() OVER (ORDER BY name COLLATE NOCASE) AS position
                 FROM memo_groups
             )
             UPDATE memo_groups SET sort_order = (SELECT position FROM ranked WHERE ranked.id = memo_groups.id);",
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
        group_id: row.get(6)?,
    })
}

fn conflict() -> AppError {
    AppError::Conflict("note changed or deleted".into())
}

fn checked_group(conn: &Connection, id: Option<Uuid>) -> AppResult<Option<String>> {
    let id = id.map(|v| v.to_string());
    if let Some(ref key) = id
        && !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memo_groups WHERE id=?1)",
            [key],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(AppError::BadRequest("unknown memo group".into()));
    }
    Ok(id)
}

impl Store {
    pub async fn memo_groups(&self) -> AppResult<MemoGroups> {
        self.database
            .read(|conn| {
                let groups = {
                    let mut stmt = conn.prepare(
                        "SELECT g.id, g.name, COUNT(n.id) FROM memo_groups g
                     LEFT JOIN quick_notes n ON n.group_id=g.id
                     GROUP BY g.id ORDER BY g.sort_order, g.id",
                    )?;
                    let rows = stmt.query_map([], |r| {
                        Ok(MemoGroup {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            count: r.get(2)?,
                        })
                    })?;
                    rows.collect::<Result<Vec<_>, _>>()?
                };
                let ungrouped = conn.query_row(
                    "SELECT COUNT(*) FROM quick_notes WHERE group_id IS NULL",
                    [],
                    |r| r.get(0),
                )?;
                Ok(MemoGroups { groups, ungrouped })
            })
            .await
    }

    pub async fn save_memo_group(
        &self,
        id: Option<Uuid>,
        input: GroupInput,
    ) -> AppResult<MemoGroup> {
        let name = input.validate()?;
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let key = id.unwrap_or_else(Uuid::new_v4).to_string();
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM memo_groups WHERE name=?1 AND id!=?2)",
                    params![name, key],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(AppError::Conflict("memo group already exists".into()));
                }
                if id.is_some() {
                    if tx.execute(
                        "UPDATE memo_groups SET name=?2 WHERE id=?1",
                        params![key, name],
                    )? == 0
                    {
                        return Err(AppError::NotFound);
                    }
                } else {
                    tx.execute(
                        "INSERT INTO memo_groups(id,name,sort_order)
                         SELECT ?1,?2,COALESCE(MAX(sort_order),0)+1 FROM memo_groups",
                        params![key, name],
                    )?;
                }
                let count = tx.query_row(
                    "SELECT COUNT(*) FROM quick_notes WHERE group_id=?1",
                    [&key],
                    |r| r.get(0),
                )?;
                tx.commit()?;
                Ok(MemoGroup {
                    id: key,
                    name,
                    count,
                })
            })
            .await
    }

    pub async fn reorder_memo_groups(&self, ids: Vec<Uuid>) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut remaining = {
                    let mut stmt = tx.prepare("SELECT id FROM memo_groups")?;
                    stmt.query_map([], |row| row.get::<_, String>(0))?
                        .collect::<Result<std::collections::HashSet<_>, _>>()?
                };
                if ids.len() != remaining.len()
                    || ids.iter().any(|id| !remaining.remove(&id.to_string()))
                {
                    return Err(AppError::Conflict("memo group list changed".into()));
                }
                {
                    let mut update =
                        tx.prepare("UPDATE memo_groups SET sort_order=?1 WHERE id=?2")?;
                    for (index, id) in ids.into_iter().enumerate() {
                        update.execute(params![index + 1, id.to_string()])?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn delete_memo_group(&self, id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let key = id.to_string();
                tx.execute(
                    "UPDATE quick_notes SET group_id=NULL,version=version+1 WHERE group_id=?1",
                    [&key],
                )?;
                if tx.execute("DELETE FROM memo_groups WHERE id=?1", [key])? == 0 {
                    return Err(AppError::NotFound);
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn list_quick_notes(
        &self,
        search: String,
        group_id: Option<Uuid>,
        ungrouped: bool,
        offset: u32,
        limit: u32,
    ) -> AppResult<Vec<QuickNote>> {
        self.database
            .read(move |conn| {
                // Keep the equality visible to SQLite so a small group can
                // seek directly into idx_memos_group even with many other notes.
                let group = if ungrouped || group_id.is_some() { "group_id IS ?4" } else { "?4 IS NULL" };
                let mut stmt = conn.prepare_cached(&format!(
                    "SELECT id, title, substr(content, 1, 400), created_at, updated_at, version, group_id
                     FROM quick_notes WHERE {group} AND (?1 = '' OR instr(lower(title), lower(?1)) > 0
                         OR instr(lower(content), lower(?1)) > 0)
                     ORDER BY updated_at DESC, id DESC LIMIT ?2 OFFSET ?3"
                ))?;
                let rows = stmt.query_map(params![search.trim(), limit, offset, group_id.map(|v| v.to_string())], note)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
            })
            .await
    }

    pub async fn quick_note(&self, id: Uuid) -> AppResult<QuickNote> {
        self.database.read(move |conn| {
            conn.query_row(
                "SELECT id, title, content, created_at, updated_at, version, group_id FROM quick_notes WHERE id=?1",
                [id.to_string()], note,
            ).optional()?.ok_or(AppError::NotFound)
        }).await
    }

    pub async fn create_quick_note(&self, input: NoteInput) -> AppResult<QuickNote> {
        let input = input.validate()?;
        self.database
            .call(move |conn| {
                let group = checked_group(conn, input.group_id.flatten())?;
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
                Ok(conn.query_row(
                    "INSERT INTO quick_notes(id, title, content, created_at, updated_at,group_id)
                 VALUES(?1, ?2, ?3, ?4, ?4,?5)
                 RETURNING id, title, content, created_at, updated_at, version, group_id",
                    params![
                        Uuid::new_v4().to_string(),
                        input.title,
                        input.content,
                        now,
                        group
                    ],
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
                let group = checked_group(conn,input.group_id.flatten())?;
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
                conn.query_row(
                    "UPDATE quick_notes SET title=?3, content=?4, updated_at=?5, version=version+1,group_id=CASE WHEN ?6 THEN ?7 ELSE group_id END
                 WHERE id=?1 AND version=?2
                 RETURNING id, title, content, created_at, updated_at, version, group_id",
                    params![id.to_string(), version, input.title, input.content, now, input.group_id.is_some(),group],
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v56_merges_both_todo_states_once_and_keeps_history() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE app_schema_migrations(version INTEGER PRIMARY KEY,name TEXT,applied_at TEXT);
            INSERT INTO app_schema_migrations VALUES (55,'quick_notes_v55','old');
            CREATE TABLE quick_notes(id TEXT PRIMARY KEY,title TEXT,content TEXT,created_at TEXT,updated_at TEXT,version INTEGER DEFAULT 1);
            INSERT INTO quick_notes VALUES('n','Note','Text','a','b',3);
            CREATE TABLE assistant_tasks(id TEXT PRIMARY KEY, seq INTEGER, kind TEXT, status TEXT, title TEXT, notes TEXT, default_instruction TEXT,created_at TEXT, updated_at TEXT, source TEXT,source_conversation_id TEXT,source_channel_id TEXT);
            INSERT INTO assistant_tasks VALUES
                ('a',1,'todo','open','Book','Link','Guide','a','b','web',NULL,NULL),
                ('b',2,'todo','done','Idea','','','c','d','wechat','chat','channel'),
                ('c',3,'manual','open','Manual','','','c','d','web',NULL,NULL),
                ('d',4,'scheduled','done','Once','','','c','d','web',NULL,NULL);
            CREATE TABLE assistant_task_schedules(task_id TEXT);
            INSERT INTO assistant_task_schedules VALUES ('d');
            CREATE TABLE assistant_task_runs(task_id TEXT REFERENCES assistant_tasks(id) ON DELETE CASCADE);
            INSERT INTO assistant_task_runs VALUES ('b'),('c');").unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        for (table, count) in [
            ("quick_notes", 3),
            ("assistant_tasks", 2),
            ("assistant_task_runs", 1),
            ("memo_legacy_runs", 1),
            ("memo_origins", 2),
        ] {
            assert_eq!(
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                count
            );
        }
        assert_eq!(conn.query_row("SELECT content FROM quick_notes WHERE id='a' AND updated_at='b' AND group_id IS NULL",[],|r|r.get::<_,String>(0)).unwrap(),"Link\n\nGuide");
        assert_eq!(
            conn.query_row("SELECT version FROM quick_notes WHERE id='n'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
    }
}
