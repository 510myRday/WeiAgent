use super::{ApiClient, AppError, AppResult, Cli, file_json, print_value, project_array};
use clap::Subcommand;
use reqwest::Method;
use serde_json::{Value, json};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Subcommand)]
pub enum MemoGroupCommand {
    List,
    Create {
        #[arg(long)]
        name: String,
    },
    Rename {
        id: Uuid,
        #[arg(long)]
        name: String,
    },
    /// Keep all memos and move them to Ungrouped.
    Delete {
        id: Uuid,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum NoteCommand {
    Group {
        #[command(subcommand)]
        command: MemoGroupCommand,
    },
    /// Move one memo without replacing its content.
    Move {
        id: Uuid,
        #[arg(long)]
        version: i64,
        #[arg(
            long,
            required_unless_present = "ungrouped",
            conflicts_with = "ungrouped"
        )]
        group: Option<Uuid>,
        #[arg(long)]
        ungrouped: bool,
    },
    List {
        #[arg(long)]
        search: Option<String>,
        #[arg(long, conflicts_with = "ungrouped")]
        group: Option<Uuid>,
        #[arg(long)]
        ungrouped: bool,
        #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    Show {
        id: Uuid,
    },
    /// JSON object with title, content and optional group_id.
    Create {
        #[arg(long)]
        file: PathBuf,
    },
    /// Replace both fields using the version from memo show.
    Edit {
        id: Uuid,
        #[arg(long)]
        version: i64,
        #[arg(long)]
        file: PathBuf,
    },
    Delete {
        id: Uuid,
        #[arg(long)]
        version: i64,
    },
}

async fn note_body(file: &std::path::Path, edit: bool) -> AppResult<Value> {
    let body = file_json(file).await?;
    if edit && (body.get("title").is_none() || body.get("content").is_none()) {
        return Err(AppError::BadRequest(
            "memo edit requires both title and content".into(),
        ));
    }
    serde_json::from_value::<crate::domain::quick_notes::NoteInput>(body.clone())?.validate()?;
    Ok(body)
}

pub(super) async fn run(cli: &Cli, command: NoteCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    let result = match command {
        NoteCommand::Group { command } => {
            let path = "/api/quick-notes/groups";
            match command {
                MemoGroupCommand::List => client.request(Method::GET, path, None).await?,
                MemoGroupCommand::Create { name } => {
                    client
                        .request(Method::POST, path, Some(json!({"name":name})))
                        .await?
                }
                MemoGroupCommand::Rename { id, name } => {
                    client
                        .request(
                            Method::PUT,
                            &format!("{path}/{id}"),
                            Some(json!({"name":name})),
                        )
                        .await?
                }
                MemoGroupCommand::Delete { id } => {
                    client
                        .request_empty(Method::DELETE, &format!("{path}/{id}"), None)
                        .await?
                }
            }
        }
        NoteCommand::Move {
            id, version, group, ..
        } => {
            let path = format!("/api/quick-notes/{id}");
            let current: Value = client.request(Method::GET, &path, None).await?;
            if current["version"] != version {
                return Err(AppError::Conflict("memo changed".into()));
            }
            let body = json!({
                "title": current["title"],
                "content": current["content"],
                "group_id": group
            });
            client
                .request(
                    Method::PUT,
                    &format!("{path}?version={version}"),
                    Some(body),
                )
                .await?
        }
        NoteCommand::List {
            group,
            ungrouped,
            search,
            limit,
            offset,
        } => {
            let mut path = format!("/api/quick-notes?limit={limit}&offset={offset}");
            if let Some(id) = group {
                path.push_str(&format!("&group_id={id}"));
            }
            if ungrouped {
                path.push_str("&ungrouped=true");
            }
            if let Some(query) = search {
                path.push_str(&format!("&search={}", urlencoding::encode(&query)));
            }
            project_array(client.request(Method::GET, &path, None).await?, |n| {
                json!({
                    "id":n["id"], "title":n["title"], "group_id":n["group_id"],"preview":n["content"], "version":n["version"], "updated_at":n["updated_at"]
                })
            })
        }
        NoteCommand::Show { id } => {
            client
                .request(Method::GET, &format!("/api/quick-notes/{id}"), None)
                .await?
        }
        NoteCommand::Create { file } => {
            client
                .request(
                    Method::POST,
                    "/api/quick-notes",
                    Some(note_body(&file, false).await?),
                )
                .await?
        }
        NoteCommand::Edit { id, version, file } => {
            client
                .request(
                    Method::PUT,
                    &format!("/api/quick-notes/{id}?version={version}"),
                    Some(note_body(&file, true).await?),
                )
                .await?
        }
        NoteCommand::Delete { id, version } => {
            client
                .request_empty(
                    Method::DELETE,
                    &format!("/api/quick-notes/{id}?version={version}"),
                    None,
                )
                .await?
        }
    };
    print_value(cli, &result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn editing_a_note_requires_both_fields_to_avoid_accidental_erasure() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("note.json");
        std::fs::write(&path, r#"{"content":"想法"}"#).unwrap();
        assert!(note_body(&path, false).await.is_ok());
        assert!(note_body(&path, true).await.is_err());
        std::fs::write(&path, r#"{"title":"","content":"想法"}"#).unwrap();
        assert!(note_body(&path, true).await.is_ok());
    }
}
