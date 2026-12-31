//! SQLite-backed storage for conversations and their messages.
//!
//! All functions here are synchronous connection-level helpers that run on the
//! dedicated database worker thread via `Database::call`. Message writes are
//! incremental (single-row INSERT/UPDATE).

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::{
    conversation_attachments::local_attachment_paths,
    image_blobs::{self, StoredImages},
    sql_util::{column_exists, now_rfc3339, parse_datetime, parse_uuid, text_column, usize_to_i64},
};
use uuid::Uuid;

use crate::{
    domain::{
        ChatMessage, ChatMessageStatus, ChatRole, ChatShortcutAction, ChatShortcutKind,
        ChatSystemEvent, ContextCheckpoint, Conversation, ConversationMessagePage,
        ConversationUsage, ModelUsage,
    },
    error::{AppError, AppResult},
};

const CONVERSATIONS_SCHEMA_VERSION: i64 = 3;
const RESPONSES_ITEMS_SCHEMA_VERSION: i64 = 4;
const CONVERSATION_METADATA_SCHEMA_VERSION: i64 = 27;
const LEGACY_SHORTCUT_METADATA_SCHEMA_VERSION: i64 = 28;
const CONVERSATION_GOAL_MODE_SCHEMA_VERSION: i64 = 36;
const CONVERSATION_TITLE_CHAR_LIMIT: usize = 80;

pub(super) const INTERRUPTED_TOOL_REASON: &str = "Tool execution was interrupted before a result was received. Do not assume it completed; retry the tool if needed.";

const CONVERSATIONS_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL,
    title TEXT NOT NULL,
    message_count INTEGER NOT NULL DEFAULT 0 CHECK (message_count >= 0),
    is_pinned INTEGER NOT NULL DEFAULT 0 CHECK (is_pinned IN (0, 1)),
    goal_mode INTEGER NOT NULL DEFAULT 0 CHECK (goal_mode IN (0, 1)),
    context_checkpoint_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conversations_agent
    ON conversations(agent_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS conversation_messages (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'tool')),
    content TEXT NOT NULL,
    reasoning_content TEXT,
    openai_response_items_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL CHECK (status IN ('done', 'streaming', 'failed')),
    created_at TEXT NOT NULL,
    tool_calls_json TEXT,
    tool_call_id TEXT,
    attachments_json TEXT NOT NULL DEFAULT '[]',
    usage_json TEXT,
    shortcut_actions_json TEXT NOT NULL DEFAULT '[]',
    system_event_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_conversation_messages_conversation
    ON conversation_messages(conversation_id, seq);
";

pub(super) fn is_generated_conversation_title(title: &str) -> bool {
    matches!(title.trim(), "" | "New Conversation" | "新会话")
}

fn title_from_content(content: &str) -> Option<String> {
    // A pasted document can be several megabytes. Stop at the title boundary.
    let mut words = content.split_whitespace();
    let first = words.next()?;
    Some(
        first
            .chars()
            .chain(words.flat_map(|word| std::iter::once(' ').chain(word.chars())))
            .take(CONVERSATION_TITLE_CHAR_LIMIT)
            .collect(),
    )
}

/// Latest model call is a snapshot of current context-window occupancy.
/// Summing every historical turn overcounts (turn1 50 + turn2 50 is still
/// ~50 tokens of context, not 100).
fn latest_usage_snapshot(usage: &ModelUsage) -> ConversationUsage {
    // The provider-normalized prompt total includes uncached, cache-read, and
    // cache-write prompt tokens. Add the latest completion because it becomes
    // part of the next request's history.
    let prompt_tokens = if usage.tokens.total_prompt_tokens > 0 {
        usage.tokens.total_prompt_tokens
    } else {
        usage
            .tokens
            .input_tokens
            .saturating_add(usage.tokens.cache_read_tokens)
            .saturating_add(usage.tokens.cache_write_tokens)
    };
    let context_tokens = prompt_tokens.saturating_add(usage.tokens.output_tokens);

    ConversationUsage {
        tokens: usage.tokens.clone(),
        total_tokens: usage.estimated_context_tokens.unwrap_or(context_tokens),
        estimated: usage.estimated_context_tokens.is_some(),
        cost_usd: usage.cost_usd,
        image_count: usage.image_count,
    }
}

pub(super) fn migrate_conversations(conn: &mut Connection) -> AppResult<()> {
    let conversations_applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [CONVERSATIONS_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if !conversations_applied {
        let tx = conn.transaction()?;
        tx.execute_batch(CONVERSATIONS_SCHEMA_SQL)?;
        tx.execute(
            "INSERT INTO app_schema_migrations (version, name, applied_at)
             VALUES (?1, ?2, ?3)",
            params![
                CONVERSATIONS_SCHEMA_VERSION,
                "conversations_sqlite_v3",
                now_rfc3339()
            ],
        )?;
        tx.commit()?;
    }

    let responses_items_applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [RESPONSES_ITEMS_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if !responses_items_applied {
        let tx = conn.transaction()?;
        let has_column = column_exists(&tx, "conversation_messages", "openai_response_items_json")?;
        if !has_column {
            tx.execute(
                "ALTER TABLE conversation_messages
                 ADD COLUMN openai_response_items_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )?;
        }
        tx.execute(
            "INSERT INTO app_schema_migrations (version, name, applied_at)
             VALUES (?1, ?2, ?3)",
            params![
                RESPONSES_ITEMS_SCHEMA_VERSION,
                "responses_reasoning_items_sqlite_v4",
                now_rfc3339()
            ],
        )?;
        tx.commit()?;
    }
    let tx = conn.transaction()?;
    if !column_exists(&tx, "conversation_messages", "shortcut_actions_json")? {
        tx.execute(
            "ALTER TABLE conversation_messages
             ADD COLUMN shortcut_actions_json TEXT NOT NULL DEFAULT '[]'",
            [],
        )?;
    }
    if !column_exists(&tx, "conversation_messages", "system_event_json")? {
        tx.execute(
            "ALTER TABLE conversation_messages ADD COLUMN system_event_json TEXT",
            [],
        )?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations (version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        params![
            CONVERSATION_METADATA_SCHEMA_VERSION,
            "conversation_message_metadata_sqlite_v27",
            now_rfc3339()
        ],
    )?;
    tx.commit()?;

    let goal_mode_applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [CONVERSATION_GOAL_MODE_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if !goal_mode_applied {
        let tx = conn.transaction()?;
        let has_conversations = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'conversations')",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if has_conversations && !column_exists(&tx, "conversations", "goal_mode")? {
            tx.execute(
                "ALTER TABLE conversations
                 ADD COLUMN goal_mode INTEGER NOT NULL DEFAULT 0 CHECK (goal_mode IN (0, 1))",
                [],
            )?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO app_schema_migrations (version, name, applied_at)
             VALUES (?1, ?2, ?3)",
            params![
                CONVERSATION_GOAL_MODE_SCHEMA_VERSION,
                "conversation_goal_mode_sqlite_v36",
                now_rfc3339()
            ],
        )?;
        tx.commit()?;
    }
    migrate_legacy_shortcut_metadata(conn)?;
    Ok(())
}

fn migrate_legacy_shortcut_metadata(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [LEGACY_SHORTCUT_METADATA_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }

    let tx = conn.transaction()?;
    if column_exists(&tx, "conversation_messages", "id")?
        && column_exists(&tx, "conversation_messages", "content")?
    {
        let legacy_messages = {
            let mut statement = tx.prepare(
                "SELECT id, content
                 FROM conversation_messages
                 WHERE shortcut_actions_json = '[]'",
            )?;
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (id, content) in legacy_messages {
            let actions = parse_legacy_shortcut_actions(&content);
            if actions.is_empty() {
                continue;
            }
            tx.execute(
                "UPDATE conversation_messages
                 SET shortcut_actions_json = ?2
                 WHERE id = ?1",
                params![id, serde_json::to_string(&actions)?],
            )?;
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations (version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        params![
            LEGACY_SHORTCUT_METADATA_SCHEMA_VERSION,
            "legacy_shortcut_metadata_v28",
            now_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn parse_legacy_shortcut_actions(content: &str) -> Vec<ChatShortcutAction> {
    content
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .filter_map(parse_legacy_shortcut_line)
        .collect()
}

fn parse_legacy_shortcut_line(line: &str) -> Option<ChatShortcutAction> {
    const PREFIXES: &[(&str, &str, ChatShortcutKind)] = &[
        ("请优先帮我使用「", "」MCP 服务。", ChatShortcutKind::Mcp),
        ("请优先帮我使用「", "」技能。", ChatShortcutKind::Skill),
        (
            "请优先帮我使用「",
            "」工具。",
            ChatShortcutKind::BuiltinTool,
        ),
        (
            "Please prioritize using the “",
            "” MCP service.",
            ChatShortcutKind::Mcp,
        ),
        (
            "Please prioritize using the “",
            "” skill.",
            ChatShortcutKind::Skill,
        ),
        (
            "Please prioritize using the “",
            "” tool.",
            ChatShortcutKind::BuiltinTool,
        ),
    ];
    PREFIXES.iter().find_map(|(prefix, suffix, kind)| {
        let name = line.strip_prefix(prefix)?.strip_suffix(suffix)?.trim();
        (!name.is_empty()).then(|| ChatShortcutAction {
            coding: None,
            kind: kind.clone(),
            id: name.to_string(),
            name: name.to_string(),
        })
    })
}

/*
 * Row mapping helpers.
 */

fn role_to_str(role: &ChatRole) -> &'static str {
    role.as_openai_role()
}

pub(super) fn role_from_str(value: &str) -> AppResult<ChatRole> {
    match value {
        "user" => Ok(ChatRole::User),
        "assistant" => Ok(ChatRole::Assistant),
        "tool" => Ok(ChatRole::Tool),
        other => Err(AppError::Database(format!("unknown chat role: {other}"))),
    }
}

fn status_to_str(status: &ChatMessageStatus) -> &'static str {
    match status {
        ChatMessageStatus::Done => "done",
        ChatMessageStatus::Streaming => "streaming",
        ChatMessageStatus::Failed => "failed",
    }
}

fn status_from_str(value: &str) -> AppResult<ChatMessageStatus> {
    match value {
        "done" => Ok(ChatMessageStatus::Done),
        "streaming" => Ok(ChatMessageStatus::Streaming),
        "failed" => Ok(ChatMessageStatus::Failed),
        other => Err(AppError::Database(format!(
            "unknown chat message status: {other}"
        ))),
    }
}

struct ConversationRow {
    id: String,
    agent_id: String,
    title: String,
    message_count: i64,
    is_pinned: i64,
    goal_mode: i64,
    context_checkpoint_json: Option<String>,
    created_at: String,
    updated_at: String,
}

const CONVERSATION_COLUMNS: &str = "id, agent_id, title, message_count, is_pinned, goal_mode,
    context_checkpoint_json, created_at, updated_at";

fn map_conversation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationRow> {
    Ok(ConversationRow {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        title: row.get(2)?,
        message_count: row.get(3)?,
        is_pinned: row.get(4)?,
        goal_mode: row.get(5)?,
        context_checkpoint_json: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn row_to_conversation(row: ConversationRow) -> AppResult<Conversation> {
    let context_checkpoint = row
        .context_checkpoint_json
        .as_deref()
        .map(serde_json::from_str::<ContextCheckpoint>)
        .transpose()?;
    Ok(Conversation {
        id: parse_uuid(&row.id, "id")?,
        agent_id: parse_uuid(&row.agent_id, "agent_id")?,
        title: row.title,
        message_count: usize::try_from(row.message_count).unwrap_or(0),
        is_pinned: row.is_pinned != 0,
        goal_mode: row.goal_mode != 0,
        context_checkpoint,
        created_at: parse_datetime(&row.created_at, "created_at")?,
        updated_at: parse_datetime(&row.updated_at, "updated_at")?,
    })
}

fn insert_conversation(conn: &Connection, conversation: &Conversation) -> AppResult<()> {
    let checkpoint_json = conversation
        .context_checkpoint
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    conn.execute(
        "INSERT INTO conversations (
            id, agent_id, title, message_count, is_pinned,
            context_checkpoint_json, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            conversation.id.to_string(),
            conversation.agent_id.to_string(),
            conversation.title,
            conversation.message_count as i64,
            i64::from(conversation.is_pinned),
            checkpoint_json,
            conversation.created_at.to_rfc3339(),
            conversation.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

const MESSAGE_COLUMNS: &str = "id, agent_id, conversation_id, role, content, reasoning_content,
    openai_response_items_json, status, created_at, tool_calls_json, tool_call_id,
    attachments_json, usage_json, shortcut_actions_json, system_event_json";

fn row_to_message(
    conn: &Connection,
    lazy_tools: bool,
    row: &rusqlite::Row<'_>,
) -> AppResult<ChatMessage> {
    fn optional_json<T: serde::de::DeserializeOwned>(
        row: &rusqlite::Row<'_>,
        index: usize,
    ) -> AppResult<Option<T>> {
        let json = row
            .get_ref(index)?
            .as_str_or_null()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(json.map(serde_json::from_str).transpose()?)
    }
    let id = parse_uuid(text_column(row, 0)?, "id")?;
    let conversation_id = parse_uuid(text_column(row, 2)?, "conversation_id")?;
    let role = role_from_str(text_column(row, 3)?)?;
    let json = text_column(row, 11)?;
    let attachments = if lazy_tools && role == ChatRole::Tool {
        image_blobs::tool_previews(conversation_id, id, json)?
    } else {
        image_blobs::read_images(conn, text_column(row, 0)?, json)?
    };
    Ok(ChatMessage {
        id,
        agent_id: parse_uuid(text_column(row, 1)?, "agent_id")?,
        conversation_id,
        role,
        content: row.get(4)?,
        reasoning_content: row.get(5)?,
        openai_response_items: serde_json::from_str(text_column(row, 6)?)?,
        status: status_from_str(text_column(row, 7)?)?,
        created_at: parse_datetime(text_column(row, 8)?, "created_at")?,
        tool_calls: optional_json(row, 9)?,
        tool_call_id: row.get(10)?,
        attachments,
        usage: optional_json(row, 12)?,
        shortcut_actions: serde_json::from_str(text_column(row, 13)?)?,
        system_event: optional_json(row, 14)?,
    })
}

fn extend_messages(
    conn: &Connection,
    lazy_tools: bool,
    messages: &mut Vec<ChatMessage>,
    mut rows: rusqlite::Rows<'_>,
) -> AppResult<()> {
    while let Some(row) = rows.next()? {
        messages.push(row_to_message(conn, lazy_tools, row)?);
    }
    Ok(())
}

struct MessageValues {
    role: &'static str,
    status: &'static str,
    openai_response_items_json: String,
    tool_calls_json: Option<String>,
    images: StoredImages,
    usage_json: Option<String>,
    shortcut_actions_json: String,
    system_event_json: Option<String>,
}

fn message_values(message: &ChatMessage) -> AppResult<MessageValues> {
    Ok(MessageValues {
        role: role_to_str(&message.role),
        status: status_to_str(&message.status),
        openai_response_items_json: serde_json::to_string(&message.openai_response_items)?,
        tool_calls_json: message
            .tool_calls
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
        images: StoredImages::prepare(&message.attachments)?,
        usage_json: message
            .usage
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
        shortcut_actions_json: serde_json::to_string(&message.shortcut_actions)?,
        system_event_json: message
            .system_event
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
    })
}

fn insert_message(
    conn: &Connection,
    conversation_id: &Uuid,
    message: &ChatMessage,
) -> AppResult<()> {
    let values = message_values(message)?;
    conn.prepare_cached(
        "INSERT INTO conversation_messages (
            id, agent_id, conversation_id, role, content, reasoning_content,
            openai_response_items_json, status, created_at, tool_calls_json,
            tool_call_id, attachments_json, usage_json
            , shortcut_actions_json, system_event_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?
    .execute(params![
        message.id.to_string(),
        message.agent_id.to_string(),
        conversation_id.to_string(),
        values.role,
        message.content,
        message.reasoning_content,
        values.openai_response_items_json,
        values.status,
        message.created_at.to_rfc3339(),
        values.tool_calls_json,
        message.tool_call_id,
        values.images.json,
        values.usage_json,
        values.shortcut_actions_json,
        values.system_event_json,
    ])?;
    values.images.link(conn, message.id)
}

/// Replaces the stored message in place (keeps its original ordering `seq`).
fn update_message(conn: &Connection, message: &ChatMessage) -> AppResult<()> {
    let values = message_values(message)?;
    conn.prepare_cached("DELETE FROM message_image_refs WHERE message_id=?1")?
        .execute([message.id.to_string()])?;
    conn.prepare_cached(
        "UPDATE conversation_messages SET
            agent_id = ?2, role = ?3, content = ?4, reasoning_content = ?5,
            openai_response_items_json = ?6, status = ?7, created_at = ?8,
            tool_calls_json = ?9, tool_call_id = ?10, attachments_json = ?11,
            usage_json = ?12, shortcut_actions_json = ?13, system_event_json = ?14
         WHERE id = ?1",
    )?
    .execute(params![
        message.id.to_string(),
        message.agent_id.to_string(),
        values.role,
        message.content,
        message.reasoning_content,
        values.openai_response_items_json,
        values.status,
        message.created_at.to_rfc3339(),
        values.tool_calls_json,
        message.tool_call_id,
        values.images.json,
        values.usage_json,
        values.shortcut_actions_json,
        values.system_event_json,
    ])?;
    values.images.link(conn, message.id)
}

fn load_conversation(conn: &Connection, id: Uuid) -> AppResult<Conversation> {
    let row = conn
        .query_row(
            &format!("SELECT {CONVERSATION_COLUMNS} FROM conversations WHERE id = ?1"),
            [id.to_string()],
            map_conversation_row,
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    row_to_conversation(row)
}

fn load_messages(conn: &Connection, conversation_id: Uuid) -> AppResult<Vec<ChatMessage>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM conversation_messages
         WHERE conversation_id = ?1 ORDER BY seq ASC"
    ))?;
    let mut messages = Vec::new();
    extend_messages(
        conn,
        false,
        &mut messages,
        stmt.query([conversation_id.to_string()])?,
    )?;
    Ok(messages)
}

fn conversation_title(conn: &Connection, id: Uuid) -> AppResult<String> {
    conn.prepare_cached("SELECT title FROM conversations WHERE id = ?1")?
        .query_row([id.to_string()], |row| row.get(0))
        .optional()?
        .ok_or(AppError::NotFound)
}

fn first_user_message_title(conn: &Connection, conversation_id: Uuid) -> AppResult<Option<String>> {
    let mut query = conn.prepare_cached(
        "SELECT content FROM conversation_messages
         WHERE conversation_id = ?1 AND role = 'user' ORDER BY seq LIMIT 1",
    )?;
    let mut rows = query.query([conversation_id.to_string()])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(title_from_content(text_column(row, 0)?))
}

/// The same transaction owns both inserts and the count. Editing a row
/// (including every streaming update) must never rescan the conversation.
fn refresh_after_insert_or_edit(
    tx: &Transaction<'_>,
    id: Uuid,
    title: &str,
    inserted: usize,
) -> AppResult<()> {
    let derived = if is_generated_conversation_title(title) {
        first_user_message_title(tx, id)?
    } else {
        None
    };
    tx.prepare_cached(
        "UPDATE conversations SET message_count = message_count + ?2, title = ?3, updated_at = ?4 WHERE id = ?1",
    )?.execute(params![id.to_string(), usize_to_i64(inserted)?, derived.as_deref().unwrap_or(title), now_rfc3339()])?;
    Ok(())
}

fn clear_checkpoint(conn: &Connection, conversation_id: Uuid) -> AppResult<()> {
    conn.execute(
        "UPDATE conversations SET context_checkpoint_json = NULL WHERE id = ?1",
        [conversation_id.to_string()],
    )?;
    Ok(())
}

/*
 * Public connection-level operations.
 */

// Checkpoint summaries belong to model context and can be many KB per row.
const LIST_COLUMNS: &str = "id, agent_id, title, message_count, is_pinned, goal_mode,
    NULL, created_at, updated_at";

pub(super) fn list_conversations_conn(
    conn: &Connection,
    owner: Uuid,
    group: bool,
) -> AppResult<Vec<Conversation>> {
    let predicate = scope_predicate(conn, owner, group)?;
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {LIST_COLUMNS} FROM conversations WHERE {predicate}
         ORDER BY is_pinned DESC, updated_at DESC, created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([owner.to_string()], map_conversation_row)?;
    rows.map(|row| row_to_conversation(row?)).collect()
}

pub(super) fn list_ids_conn(conn: &Connection, owner: Uuid, group: bool) -> AppResult<Vec<Uuid>> {
    let predicate = scope_predicate(conn, owner, group)?;
    let mut stmt =
        conn.prepare_cached(&format!("SELECT id FROM conversations WHERE {predicate}"))?;
    let ids = stmt.query_map([owner.to_string()], |row| row.get::<_, String>(0))?;
    ids.map(|value| parse_uuid(&value?, "conversation_id"))
        .collect()
}

fn scope_predicate(conn: &Connection, owner: Uuid, group: bool) -> AppResult<&'static str> {
    let (exists, predicate) = if group {
        (
            "SELECT 1 FROM chat_groups WHERE id=?1",
            "id IN (SELECT conversation_id FROM group_conversations WHERE group_id=?1)",
        )
    } else {
        (
            "SELECT 1 FROM agents WHERE id=?1",
            "agent_id = ?1 AND id NOT IN (SELECT conversation_id FROM group_conversations)",
        )
    };
    conn.prepare_cached(exists)?
        .query_row([owner.to_string()], |_| Ok(()))
        .optional()?
        .ok_or(AppError::NotFound)?;
    Ok(predicate)
}

pub(super) fn get_conversation_conn(conn: &Connection, id: Uuid) -> AppResult<Conversation> {
    load_conversation(conn, id)
}

pub(super) fn create_conversation_conn(
    conn: &Connection,
    conversation: &Conversation,
) -> AppResult<()> {
    insert_conversation(conn, conversation)
}

pub(super) fn update_conversation_conn(
    conn: &mut Connection,
    id: Uuid,
    is_pinned: bool,
    title: Option<String>,
    goal_mode: Option<bool>,
) -> AppResult<Conversation> {
    let tx = conn.transaction()?;
    let mut conversation = load_conversation(&tx, id)?;
    conversation.is_pinned = is_pinned;
    conversation.updated_at = Utc::now();
    if let Some(title) = title {
        let title = title.trim();
        if !title.is_empty() {
            conversation.title = title.to_string();
        }
    }
    if let Some(goal_mode) = goal_mode {
        conversation.goal_mode = goal_mode;
    }
    tx.execute(
        "UPDATE conversations SET is_pinned = ?2, title = ?3, goal_mode = ?4, updated_at = ?5 WHERE id = ?1",
        params![
            id.to_string(),
            i64::from(conversation.is_pinned),
            conversation.title,
            i64::from(conversation.goal_mode),
            conversation.updated_at.to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(conversation)
}

pub(super) fn set_conversation_goal_mode_conn(
    conn: &mut Connection,
    id: Uuid,
    goal_mode: bool,
) -> AppResult<Conversation> {
    let tx = conn.transaction()?;
    let mut conversation = load_conversation(&tx, id)?;
    conversation.goal_mode = goal_mode;
    conversation.updated_at = Utc::now();
    tx.execute(
        "UPDATE conversations SET goal_mode = ?2, updated_at = ?3 WHERE id = ?1",
        params![
            id.to_string(),
            i64::from(conversation.goal_mode),
            conversation.updated_at.to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(conversation)
}

pub(super) fn update_conversation_title_conn(
    conn: &mut Connection,
    id: Uuid,
    title: String,
) -> AppResult<Conversation> {
    let tx = conn.transaction()?;
    let mut conversation = load_conversation(&tx, id)?;
    conversation.title = title;
    conversation.updated_at = Utc::now();
    tx.execute(
        "UPDATE conversations SET title = ?2, updated_at = ?3 WHERE id = ?1",
        params![
            id.to_string(),
            conversation.title,
            conversation.updated_at.to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(conversation)
}

pub(super) fn delete_conversation_conn(conn: &mut Connection, id: Uuid) -> AppResult<Vec<String>> {
    let tx = conn.transaction()?;
    let removed = local_attachment_paths(&tx, id, i64::MIN)?;
    tx.execute(
        "DELETE FROM conversation_messages WHERE conversation_id = ?1",
        [id.to_string()],
    )?;
    let deleted = tx.execute("DELETE FROM conversations WHERE id = ?1", [id.to_string()])?;
    if deleted == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit()?;
    Ok(removed)
}

pub(super) fn delete_agent_conversations_conn(
    tx: &Transaction<'_>,
    agent_id: Uuid,
) -> AppResult<Vec<(Uuid, Vec<String>)>> {
    let mut removed = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id FROM conversations WHERE agent_id = ?1")?;
        let mut rows = stmt.query([agent_id.to_string()])?;
        while let Some(row) = rows.next()? {
            let id = parse_uuid(&row.get::<_, String>(0)?, "conversation_id")?;
            removed.push((id, local_attachment_paths(tx, id, i64::MIN)?));
        }
    }
    tx.execute(
        "DELETE FROM conversation_messages WHERE conversation_id IN (
            SELECT id FROM conversations WHERE agent_id = ?1
         )",
        [agent_id.to_string()],
    )?;
    tx.execute(
        "DELETE FROM conversations WHERE agent_id = ?1",
        [agent_id.to_string()],
    )?;
    Ok(removed)
}

pub(super) fn ensure_conversation_exists(conn: &Connection, id: Uuid) -> AppResult<()> {
    conn.prepare_cached("SELECT 1 FROM conversations WHERE id = ?1")?
        .query_row([id.to_string()], |_| Ok(()))
        .optional()?
        .ok_or(AppError::NotFound)
}

#[cfg(test)]
pub(super) fn read_messages_conn(
    conn: &Connection,
    conversation_id: Uuid,
) -> AppResult<Vec<ChatMessage>> {
    ensure_conversation_exists(conn, conversation_id)?;
    load_messages(conn, conversation_id)
}

/// Read just the active context and its checkpoint in the same snapshot.
/// A metadata-only boundary stands in for the covered messages; the app
/// replaces it with the checkpoint summary before preparing model input.
pub(super) fn read_context_conn(
    conn: &Connection,
    conversation_id: Uuid,
) -> AppResult<(Vec<ChatMessage>, Option<ContextCheckpoint>)> {
    let conversation = load_conversation(conn, conversation_id)?;
    let checkpoint = conversation.context_checkpoint;
    if let Some(checkpoint) = checkpoint
        .as_ref()
        .filter(|checkpoint| !checkpoint.summary.trim().is_empty())
    {
        let boundary: Option<i64> = conn
            .query_row(
                "SELECT seq FROM conversation_messages WHERE conversation_id = ?1 AND id = ?2",
                params![
                    conversation_id.to_string(),
                    checkpoint.covers_until_message_id.to_string()
                ],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(boundary) = boundary {
            let mut messages = vec![ChatMessage {
                id: checkpoint.covers_until_message_id,
                agent_id: conversation.agent_id,
                conversation_id,
                role: ChatRole::User,
                content: String::new(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: checkpoint.created_at,
                tool_calls: None,
                tool_call_id: None,
                attachments: Vec::new(),
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            }];
            let mut statement = conn.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM conversation_messages WHERE conversation_id = ?1 AND seq > ?2 ORDER BY seq"
            ))?;
            extend_messages(
                conn,
                false,
                &mut messages,
                statement.query(params![conversation_id.to_string(), boundary])?,
            )?;
            return Ok((messages, Some(checkpoint.clone())));
        }
    }
    Ok((load_messages(conn, conversation_id)?, checkpoint))
}

pub(super) fn read_message_page_conn(
    conn: &Connection,
    conversation_id: Uuid,
    before: Option<Uuid>,
    limit: usize,
    lazy_tools: bool,
) -> AppResult<ConversationMessagePage> {
    ensure_conversation_exists(conn, conversation_id)?;
    let conversation_key = conversation_id.to_string();
    let end_seq = match before {
        Some(cursor) => conn
            .query_row(
                "SELECT seq FROM conversation_messages WHERE conversation_id = ?1 AND id = ?2",
                params![conversation_key, cursor.to_string()],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(|| AppError::BadRequest("message cursor was not found".to_string()))?
            .saturating_sub(1),
        None => i64::MAX,
    };
    let offset = i64::try_from(limit.max(1) - 1).unwrap_or(i64::MAX);
    let boundary: Option<i64> = conn
        .query_row(
            "SELECT seq FROM conversation_messages
             WHERE conversation_id = ?1 AND seq <= ?2
             ORDER BY seq DESC LIMIT 1 OFFSET ?3",
            params![conversation_key, end_seq, offset],
            |row| row.get(0),
        )
        .optional()?;
    // Extend the page back to the start of its first user turn. If fewer
    // than `limit` messages remain, include the entire remaining history.
    let start: Option<i64> = if let Some(boundary) = boundary {
        conn.query_row(
            "SELECT seq FROM conversation_messages
             WHERE conversation_id = ?1 AND role = 'user' AND seq <= ?2
             ORDER BY seq DESC LIMIT 1",
            params![conversation_key, boundary],
            |row| row.get(0),
        )
        .optional()?
    } else {
        None
    };
    let start: Option<i64> = match start {
        Some(start) => Some(start),
        None => conn.query_row(
            "SELECT MIN(seq) FROM conversation_messages WHERE conversation_id = ?1 AND seq <= ?2",
            params![conversation_key, end_seq],
            |row| row.get(0),
        )?,
    };
    // Provider continuity items are never serialized to chat clients.
    let columns = MESSAGE_COLUMNS.replace("openai_response_items_json", "'[]'");
    let mut messages = Vec::new();
    let mut has_more = false;
    if let Some(start) = start {
        let mut statement = conn.prepare(&format!(
            "SELECT {columns} FROM conversation_messages
             WHERE conversation_id = ?1 AND seq >= ?2 AND seq <= ?3 ORDER BY seq"
        ))?;
        extend_messages(
            conn,
            lazy_tools,
            &mut messages,
            statement.query(params![conversation_key, start, end_seq])?,
        )?;
        has_more = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_messages WHERE conversation_id = ?1 AND seq < ?2)",
            params![conversation_key, start],
            |row| row.get(0),
        )?;
    }
    let next_cursor = if has_more {
        messages.first().map(|message| message.id)
    } else {
        None
    };
    Ok(ConversationMessagePage {
        messages,
        next_cursor,
        has_more,
        usage: latest_usage(conn, conversation_id)?,
    })
}

pub(super) fn read_usage_conn(
    conn: &Connection,
    conversation_id: Uuid,
) -> AppResult<ConversationUsage> {
    ensure_conversation_exists(conn, conversation_id)?;
    latest_usage(conn, conversation_id)
}

fn latest_usage(conn: &Connection, conversation_id: Uuid) -> AppResult<ConversationUsage> {
    // Walk newest-first so a compaction marker wins over the model usage that
    // preceded it, while any later model call still wins over the marker.
    let mut stmt = conn.prepare(
        "SELECT usage_json, system_event_json FROM conversation_messages
         WHERE conversation_id = ?1
           AND (usage_json IS NOT NULL OR system_event_json IS NOT NULL)
         ORDER BY seq DESC",
    )?;
    let mut rows = stmt.query([conversation_id.to_string()])?;
    while let Some(row) = rows.next()? {
        let usage_json: Option<String> = row.get(0)?;
        if let Some(usage_json) = usage_json {
            let usage: ModelUsage = serde_json::from_str(&usage_json)?;
            return Ok(latest_usage_snapshot(&usage));
        }
        let system_event_json: Option<String> = row.get(1)?;
        let Some(system_event_json) = system_event_json else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<ChatSystemEvent>(&system_event_json) else {
            continue;
        };
        let ChatSystemEvent::ContextCompacted(event) = event;
        return Ok(ConversationUsage {
            total_tokens: event.after_tokens,
            estimated: true,
            ..ConversationUsage::default()
        });
    }
    Ok(ConversationUsage::default())
}

pub(super) fn append_messages_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
    messages: &[ChatMessage],
) -> AppResult<()> {
    let tx = conn.transaction()?;
    let title = conversation_title(&tx, conversation_id)?;
    for message in messages {
        insert_message(&tx, &conversation_id, message)?;
    }
    refresh_after_insert_or_edit(&tx, conversation_id, &title, messages.len())?;
    tx.commit()?;
    Ok(())
}

pub(super) fn upsert_message_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
    message: &ChatMessage,
) -> AppResult<()> {
    let tx = conn.transaction()?;
    let conversation = load_conversation(&tx, conversation_id)?;
    let existing_seq: Option<i64> = tx
        .query_row(
            "SELECT seq FROM conversation_messages WHERE id = ?1 AND conversation_id = ?2",
            params![message.id.to_string(), conversation_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(message_seq) = existing_seq {
        // Rewriting history at or before the checkpoint boundary invalidates
        // the compaction summary.
        let checkpoint_seq = conversation
            .context_checkpoint
            .as_ref()
            .map(|checkpoint| {
                tx.query_row(
                    "SELECT seq FROM conversation_messages
                     WHERE id = ?1 AND conversation_id = ?2",
                    params![
                        checkpoint.covers_until_message_id.to_string(),
                        conversation_id.to_string()
                    ],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
            })
            .transpose()?
            .flatten();
        let invalidates_checkpoint = conversation.context_checkpoint.is_some()
            && checkpoint_seq.is_none_or(|checkpoint_seq| message_seq <= checkpoint_seq);
        update_message(&tx, message)?;
        if invalidates_checkpoint {
            clear_checkpoint(&tx, conversation_id)?;
        }
    } else {
        insert_message(&tx, &conversation_id, message)?;
    }
    refresh_after_insert_or_edit(
        &tx,
        conversation_id,
        &conversation.title,
        usize::from(existing_seq.is_none()),
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn truncate_from_message_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
    message_id: Uuid,
) -> AppResult<Vec<String>> {
    let tx = conn.transaction()?;
    let conversation = load_conversation(&tx, conversation_id)?;
    let key = conversation_id.to_string();
    let (boundary, role): (i64, String) = tx
        .query_row(
            "SELECT seq, role FROM conversation_messages WHERE conversation_id = ?1 AND id = ?2",
            params![key, message_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| {
            AppError::BadRequest("restart message does not belong to this conversation".to_string())
        })?;
    if role != "user" {
        return Err(AppError::BadRequest(
            "conversation can only restart from a user message".to_string(),
        ));
    }

    let tracks_first = is_generated_conversation_title(&conversation.title)
        || first_user_message_title(&tx, conversation_id)?.as_deref()
            == Some(conversation.title.as_str());
    // Cleanup needs only local paths in the discarded suffix, never the
    // full transcript, reasoning, tool payloads, or embedded image data.
    let removed = local_attachment_paths(&tx, conversation_id, boundary)?;
    tx.execute(
        "DELETE FROM conversation_messages WHERE conversation_id = ?1 AND seq >= ?2",
        params![key, boundary],
    )?;
    if let Some(checkpoint) = conversation.context_checkpoint {
        let survives: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_messages WHERE conversation_id = ?1 AND id = ?2)",
            params![key, checkpoint.covers_until_message_id.to_string()], |row| row.get(0)
        )?;
        if !survives {
            clear_checkpoint(&tx, conversation_id)?;
        }
    }
    let title = if tracks_first {
        first_user_message_title(&tx, conversation_id)?.unwrap_or_else(|| "New Conversation".into())
    } else {
        conversation.title
    };
    tx.execute(
        "UPDATE conversations SET message_count = (
            SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?1
         ), title = ?2, updated_at = ?3 WHERE id = ?1",
        params![key, title, now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(removed)
}

pub(super) fn fail_streaming_messages_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
) -> AppResult<()> {
    let tx = conn.transaction()?;
    let title = conversation_title(&tx, conversation_id)?;
    let changed = tx.execute(
        "UPDATE conversation_messages SET status = 'failed' WHERE conversation_id = ?1 AND status = 'streaming'",
        [conversation_id.to_string()],
    )? > 0;
    let repaired = append_interrupted_tool_outputs(&tx, conversation_id)?;
    if changed || repaired > 0 {
        refresh_after_insert_or_edit(&tx, conversation_id, &title, repaired)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn repair_incomplete_tool_calls_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
) -> AppResult<()> {
    let tx = conn.transaction()?;
    let title = conversation_title(&tx, conversation_id)?;
    let repaired = append_interrupted_tool_outputs(&tx, conversation_id)?;
    if repaired > 0 {
        refresh_after_insert_or_edit(&tx, conversation_id, &title, repaired)?;
    }
    tx.commit()?;
    Ok(())
}

// A suffix deletion can remove an output for an earlier call, and SQLite can
// reuse the deleted seq. Invalidate progress in the same transaction.
pub(super) const REPAIR_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS conversation_repair_progress(
    conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
    checked_seq INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS rewind_tool_repair_on_delete AFTER DELETE ON conversation_messages
BEGIN
    DELETE FROM conversation_repair_progress WHERE conversation_id=OLD.conversation_id AND checked_seq>=OLD.seq;
END;
CREATE TRIGGER IF NOT EXISTS rewind_tool_repair_on_edit
AFTER UPDATE OF role,tool_calls_json,tool_call_id ON conversation_messages
WHEN OLD.role IS NOT NEW.role OR OLD.tool_calls_json IS NOT NEW.tool_calls_json OR OLD.tool_call_id IS NOT NEW.tool_call_id
BEGIN
    DELETE FROM conversation_repair_progress WHERE conversation_id=OLD.conversation_id AND checked_seq>=OLD.seq;
END;";

fn append_interrupted_tool_outputs(
    tx: &Transaction<'_>,
    conversation_id: Uuid,
) -> AppResult<usize> {
    let key = conversation_id.to_string();
    let checked: i64 = tx.query_row(
        "SELECT COALESCE((SELECT checked_seq FROM conversation_repair_progress WHERE conversation_id=?1),0)",
        [&key],
        |row| row.get(0),
    )?;
    let latest: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq),0) FROM conversation_messages WHERE conversation_id=?1",
        [&key],
        |row| row.get(0),
    )?;
    if latest <= checked {
        return Ok(0);
    }
    // Everything through checked was paired in a committed transaction. A
    // provider may reuse an old call id in a later turn.
    let completed_call_ids = {
        let mut statement = tx.prepare(
            "SELECT tool_call_id FROM conversation_messages
             WHERE conversation_id = ?1 AND seq > ?2 AND role = 'tool' AND tool_call_id IS NOT NULL",
        )?;
        statement
            .query_map(params![key, checked], |row| row.get::<_, String>(0))?
            .collect::<Result<std::collections::HashSet<_>, _>>()?
    };
    let mut repaired_call_ids = std::collections::HashSet::new();
    let incomplete_calls = {
        let mut statement = tx.prepare(
            "SELECT agent_id, tool_calls_json FROM conversation_messages
             WHERE conversation_id = ?1 AND seq > ?2 AND role = 'assistant' AND tool_calls_json IS NOT NULL ORDER BY seq",
        )?;
        let mut rows = statement.query(params![key, checked])?;
        let mut incomplete = Vec::new();
        while let Some(row) = rows.next()? {
            let agent = parse_uuid(text_column(row, 0)?, "agent_id")?;
            let calls: serde_json::Value = serde_json::from_str(text_column(row, 1)?)?;
            for call in calls.as_array().into_iter().flatten() {
                if let Some(id) = call.get("id").and_then(serde_json::Value::as_str)
                    && !completed_call_ids.contains(id)
                    && repaired_call_ids.insert(id.to_string())
                {
                    incomplete.push((agent, id.to_string()));
                }
            }
        }
        incomplete
    };
    let repaired = incomplete_calls.len();

    for (agent_id, call_id) in incomplete_calls {
        let message = ChatMessage {
            id: Uuid::new_v4(),
            agent_id,
            conversation_id,
            role: ChatRole::Tool,
            content: serde_json::to_string(&crate::domain::ToolResult::Interrupted {
                reason: INTERRUPTED_TOOL_REASON.to_string(),
            })?,
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: Utc::now(),
            tool_calls: None,
            tool_call_id: Some(call_id),
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        };
        insert_message(tx, &conversation_id, &message)?;
    }
    tx.execute(
        "INSERT INTO conversation_repair_progress(conversation_id,checked_seq)
         VALUES(?1,(SELECT MAX(seq) FROM conversation_messages WHERE conversation_id=?1))
         ON CONFLICT(conversation_id) DO UPDATE SET checked_seq=excluded.checked_seq",
        [&key],
    )?;
    Ok(repaired)
}

pub(super) fn write_checkpoint_conn(
    conn: &mut Connection,
    conversation_id: Uuid,
    checkpoint: &ContextCheckpoint,
) -> AppResult<()> {
    let tx = conn.transaction()?;
    load_conversation(&tx, conversation_id)?;
    tx.execute(
        "UPDATE conversations SET context_checkpoint_json = ?2, updated_at = ?3 WHERE id = ?1",
        params![
            conversation_id.to_string(),
            serde_json::to_string(checkpoint)?,
            now_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn context_reads_only_the_checkpoint_tail_and_falls_back_for_stale_boundaries() {
        let mut conn = Connection::open_in_memory().unwrap();
        let (conversation, messages) = message_fixture(&conn);
        let mut checkpoint = ContextCheckpoint {
            summary: "covered history".into(),
            covers_until_message_id: messages[5].id,
            created_at: Utc::now(),
            generation: 1,
            source_tokens_estimate: 100,
            task_plan_snapshot: None,
        };
        write_checkpoint_conn(&mut conn, conversation, &checkpoint).unwrap();
        conn.execute(
            "UPDATE conversation_messages SET attachments_json='invalid' WHERE id=?1",
            [messages[0].id.to_string()],
        )
        .unwrap();
        repair_incomplete_tool_calls_conn(&mut conn, conversation).unwrap();
        let (context, saved) = read_context_conn(&conn, conversation).unwrap();
        assert_eq!(saved.unwrap().covers_until_message_id, messages[5].id);
        assert_eq!(context.len(), 7);
        assert_eq!(context[0].id, messages[5].id);
        assert!(context[0].attachments.is_empty());
        assert_eq!(context[1].id, messages[6].id);
        conn.execute(
            "UPDATE conversation_messages SET attachments_json='[]' WHERE id=?1",
            [messages[0].id.to_string()],
        )
        .unwrap();
        checkpoint.covers_until_message_id = Uuid::new_v4();
        write_checkpoint_conn(&mut conn, conversation, &checkpoint).unwrap();
        let (context, _) = read_context_conn(&conn, conversation).unwrap();
        assert_eq!(context.len(), 12);
        assert_eq!(context[0].id, messages[0].id);
    }

    fn message_fixture(conn: &Connection) -> (Uuid, Vec<ChatMessage>) {
        conn.execute_batch(CONVERSATIONS_SCHEMA_SQL).unwrap();
        conn.execute_batch(image_blobs::SCHEMA).unwrap();
        conn.execute_batch(REPAIR_SCHEMA).unwrap();
        let conversation_id = Uuid::new_v4();
        let agent_id = Uuid::new_v4();
        let now = Utc::now();
        insert_conversation(
            conn,
            &Conversation {
                id: conversation_id,
                agent_id,
                title: "Page test".into(),
                message_count: 12,
                is_pinned: false,
                goal_mode: false,
                context_checkpoint: None,
                created_at: now,
                updated_at: now,
            },
        )
        .unwrap();
        let messages = (0..12)
            .map(|index| {
                let message: ChatMessage = serde_json::from_value(serde_json::json!({
                    "id": Uuid::new_v4(), "agent_id": agent_id, "conversation_id": conversation_id,
                    "role": if index % 2 == 0 { "user" } else { "assistant" },
                    "content": index.to_string(), "created_at": now,
                }))
                .unwrap();
                insert_message(conn, &conversation_id, &message).unwrap();
                message
            })
            .collect();
        (conversation_id, messages)
    }

    #[test]
    fn incremental_tool_repair_rechecks_edited_and_truncated_history() {
        let mut conn = Connection::open_in_memory().unwrap();
        let (id, messages) = message_fixture(&conn);
        repair_incomplete_tool_calls_conn(&mut conn, id).unwrap();
        let mut edited = messages[1].clone();
        edited.tool_calls = Some(serde_json::json!([{"id":"reused"}]));
        upsert_message_conn(&mut conn, id, &edited).unwrap();
        repair_incomplete_tool_calls_conn(&mut conn, id).unwrap();
        assert_eq!(load_messages(&conn, id).unwrap().len(), 13);
        // Removing the result must make its earlier call eligible again.
        truncate_from_message_conn(&mut conn, id, messages[2].id).unwrap();
        repair_incomplete_tool_calls_conn(&mut conn, id).unwrap();
        assert_eq!(load_messages(&conn, id).unwrap().len(), 3);
        edited.id = Uuid::new_v4();
        append_messages_conn(&mut conn, id, &[edited]).unwrap();
        // A previous turn's output with the same ID cannot complete a new call.
        repair_incomplete_tool_calls_conn(&mut conn, id).unwrap();
        repair_incomplete_tool_calls_conn(&mut conn, id).unwrap();
        assert_eq!(load_messages(&conn, id).unwrap().len(), 5);
    }

    #[test]
    fn counts_follow_committed_inserts_and_ignore_edits_and_rolled_back_batches() {
        let mut conn = Connection::open_in_memory().unwrap();
        let (id, messages) = message_fixture(&conn);
        let mut new = messages[1].clone();
        new.id = Uuid::new_v4();
        assert!(append_messages_conn(&mut conn, id, &[new.clone(), messages[0].clone()]).is_err());
        assert_eq!(load_conversation(&conn, id).unwrap().message_count, 12);
        upsert_message_conn(&mut conn, id, &new).unwrap();
        new.content = "updated".into();
        upsert_message_conn(&mut conn, id, &new).unwrap();
        assert_eq!(load_conversation(&conn, id).unwrap().message_count, 13);
        assert_eq!(load_messages(&conn, id).unwrap().len(), 13);
    }

    #[test]
    fn restart_reads_only_discarded_paths_and_preserves_custom_titles() {
        let mut conn = Connection::open_in_memory().unwrap();
        let (id, messages) = message_fixture(&conn);
        conn.execute(
            "UPDATE conversation_messages SET attachments_json='invalid' WHERE id=?1",
            [messages[0].id.to_string()],
        )
        .unwrap();
        conn.execute("UPDATE conversation_messages SET reasoning_content='irrelevant', usage_json='invalid', attachments_json=?1 WHERE id=?2",
            params![r#"[{"source_type":"base64","data":"ignored"},{"source_type":"url","url":"ignored"},{"source_type":"local","path":"image.png"}]"#, messages[11].id.to_string()]).unwrap();
        assert!(truncate_from_message_conn(&mut conn, id, messages[11].id).is_err());
        assert_eq!(
            truncate_from_message_conn(&mut conn, id, messages[10].id).unwrap(),
            ["image.png"]
        );
        let conversation = load_conversation(&conn, id).unwrap();
        assert_eq!(conversation.message_count, 10);
        assert_eq!(conversation.title, "Page test");
        assert_eq!(title_from_content("  甲  乙   ").as_deref(), Some("甲 乙"));
        assert_eq!(
            title_from_content(&"甲".repeat(100))
                .unwrap()
                .chars()
                .count(),
            CONVERSATION_TITLE_CHAR_LIMIT
        );
    }

    #[test]
    fn pagination_handles_empty_pages_and_rejects_foreign_cursors() {
        let conn = Connection::open_in_memory().unwrap();
        let (conversation, messages) = message_fixture(&conn);
        let page =
            read_message_page_conn(&conn, conversation, Some(messages[0].id), 5, false).unwrap();
        assert!(page.messages.is_empty());
        assert!(!page.has_more);
        assert!(page.next_cursor.is_none());
        let all = read_message_page_conn(&conn, conversation, None, usize::MAX, false).unwrap();
        assert_eq!(all.messages.len(), messages.len());
        let zero = read_message_page_conn(&conn, conversation, None, 0, false).unwrap();
        assert_eq!(zero.messages.len(), 2);
        let (other, _) = message_fixture(&conn);
        assert!(matches!(
            read_message_page_conn(&conn, other, Some(messages[0].id), 5, false),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn pagination_does_not_decode_messages_outside_the_requested_page() {
        let conn = Connection::open_in_memory().unwrap();
        let (conversation, messages) = message_fixture(&conn);
        // An old row with invalid attachment metadata must not be read to
        // serve the newest page. This detects accidental full-history reads.
        conn.execute(
            "UPDATE conversation_messages SET attachments_json = 'invalid' WHERE id = ?1",
            [messages[0].id.to_string()],
        )
        .unwrap();
        let page = read_message_page_conn(&conn, conversation, None, 3, false).unwrap();
        assert_eq!(
            page.messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            messages[8..]
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>()
        );
        assert!(page.has_more);
        assert_eq!(page.next_cursor, Some(messages[8].id));
    }

    #[test]
    fn localized_generated_titles_are_placeholders() {
        assert!(is_generated_conversation_title("New Conversation"));
        assert!(is_generated_conversation_title("新会话"));
        assert!(!is_generated_conversation_title("用户输入的标题"));
    }

    #[test]
    fn goal_mode_migration_does_not_reuse_the_group_chat_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
             );
             INSERT INTO app_schema_migrations (version, name, applied_at) VALUES
                (3, 'conversations_sqlite_v3', '2026-01-01T00:00:00Z'),
                (28, 'legacy_shortcut_metadata_v28', '2026-01-01T00:00:00Z'),
                (29, 'group_chat_v1', '2026-01-01T00:00:00Z');
             CREATE TABLE conversations (
                id TEXT PRIMARY KEY NOT NULL,
                agent_id TEXT NOT NULL,
                title TEXT NOT NULL,
                message_count INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                context_checkpoint_json TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE TABLE conversation_messages (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                openai_response_items_json TEXT NOT NULL DEFAULT '[]',
                shortcut_actions_json TEXT NOT NULL DEFAULT '[]',
                system_event_json TEXT
             );",
        )
        .unwrap();

        migrate_conversations(&mut conn).unwrap();

        let goal_mode_column: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM pragma_table_info('conversations')
                    WHERE name = 'goal_mode'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(goal_mode_column);
        let marker: String = conn
            .query_row(
                "SELECT name FROM app_schema_migrations WHERE version = 36",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marker, "conversation_goal_mode_sqlite_v36");
    }

    #[test]
    fn legacy_shortcut_metadata_migration_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
             );
             INSERT INTO app_schema_migrations (version, name, applied_at)
             VALUES (3, 'conversations_sqlite_v3', '2026-01-01T00:00:00Z');
             CREATE TABLE conversation_messages (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                shortcut_actions_json TEXT NOT NULL DEFAULT '[]'
             );
             INSERT INTO conversation_messages (id, content)
             VALUES ('legacy', '请优先帮我使用「搜索」工具。\n\n查找资料');",
        )
        .unwrap();

        migrate_conversations(&mut conn).unwrap();
        let actions: serde_json::Value = conn
            .query_row(
                "SELECT shortcut_actions_json FROM conversation_messages WHERE id = 'legacy'",
                [],
                |row| row.get::<_, String>(0),
            )
            .map(|value| serde_json::from_str(&value).unwrap())
            .unwrap();
        assert_eq!(actions[0]["kind"], "builtin_tool");
        assert_eq!(actions[0]["name"], "搜索");

        migrate_conversations(&mut conn).unwrap();
        let migration_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM app_schema_migrations WHERE version = 28",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(migration_count, 1);
    }
}
