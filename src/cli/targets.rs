//! Resolve task executors, their conversations and notification destinations.
use super::{ApiClient, AppError, AppResult, Cli, print_value, project_array};
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Subcommand)]
pub enum GroupCommand {
    List,
    Show {
        group_id: Uuid,
    },
    Create(GroupArgs),
    /// Replace the name and complete roster. Read the group before editing.
    Edit {
        group_id: Uuid,
        #[command(flatten)]
        fields: GroupArgs,
    },
    Conversations {
        group_id: Uuid,
    },
}

#[derive(Debug, Clone, Args)]
pub struct GroupArgs {
    #[arg(long)]
    name: String,
    /// Agent receiving ordinary messages and coordinating work.
    #[arg(long)]
    coordinator: Uuid,
    /// Repeat for each subagent, or supply comma-separated IDs.
    #[arg(long, required = true, value_delimiter = ',')]
    member: Vec<Uuid>,
}

impl GroupArgs {
    fn body(self) -> AppResult<Value> {
        if self.member.contains(&self.coordinator) {
            return Err(AppError::BadRequest(
                "the coordinator cannot also be a subagent".into(),
            ));
        }
        Ok(
            json!({"name":self.name, "coordinator_agent_id":self.coordinator, "member_ids":self.member}),
        )
    }
}

#[derive(Debug, Clone, Subcommand)]
pub enum ChannelCommand {
    List,
    Show { channel_id: Uuid },
}

async fn show(client: &ApiClient, path: &str, id: Uuid) -> AppResult<Value> {
    let items: Vec<Value> = client.request(Method::GET, path, None).await?;
    let id = id.to_string();
    items
        .into_iter()
        .find(|item| item["id"] == id)
        .ok_or(AppError::NotFound)
}

pub(super) async fn conversations(client: &ApiClient, path: &str) -> AppResult<Value> {
    let items = client.request(Method::GET, path, None).await?;
    Ok(project_array(items, |c| {
        json!({
            "id": c["id"], "title": c["title"], "agent_id": c["agent_id"],
            "message_count": c["message_count"], "updated_at": c["updated_at"]
        })
    }))
}

pub(super) async fn run_group(cli: &Cli, command: GroupCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    let result = match command {
        GroupCommand::List => client.request(Method::GET, "/api/groups", None).await?,
        GroupCommand::Show { group_id } => show(&client, "/api/groups", group_id).await?,
        GroupCommand::Create(fields) => {
            client
                .request(Method::POST, "/api/groups", Some(fields.body()?))
                .await?
        }
        GroupCommand::Edit { group_id, fields } => {
            client
                .request(
                    Method::PUT,
                    &format!("/api/groups/{group_id}"),
                    Some(fields.body()?),
                )
                .await?
        }
        GroupCommand::Conversations { group_id } => {
            conversations(&client, &format!("/api/groups/{group_id}/conversations")).await?
        }
    };
    print_value(cli, &result)
}

// Allowlist operational metadata. Channel responses can contain login URLs,
// QR codes, inbound message previews and Feishu member identifiers.
fn channel_summary(c: &Value) -> Value {
    json!({
        "id": c["id"], "kind": c["kind"], "name": c["name"],
        "agent_id": c["agent_id"], "group_id": c["group_id"],
        "conversation_id": c["conversation_id"], "status": c["status"],
        "enabled": c["enabled"], "connected": c["connected"],
        "binding_valid": c["binding_valid"], "notifications_enabled": c["notifications_enabled"],
        "notification_target": c["feishu_options"]["notification_target"],
        "pending_messages": c["pending_messages"], "failed_messages": c["failed_messages"]
    })
}

pub(super) async fn run_channel(cli: &Cli, command: ChannelCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    let result = match command {
        ChannelCommand::List => project_array(
            client.request(Method::GET, "/api/channels", None).await?,
            channel_summary,
        ),
        ChannelCommand::Show { channel_id } => {
            channel_summary(&show(&client, "/api/channels", channel_id).await?)
        }
    };
    print_value(cli, &result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn group_command_requires_disjoint_roles_and_accepts_multiple_members() {
        let lead = Uuid::new_v4();
        let members = [Uuid::new_v4(), Uuid::new_v4()];
        let base = [
            "weiagent",
            "group",
            "create",
            "--name",
            "Team",
            "--coordinator",
        ];
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                base.into_iter()
                    .chain([lead.to_string().as_str()])
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&[]).is_err());
        let body = |args: &[&str]| {
            let Some(super::super::Command::Group {
                command: GroupCommand::Create(fields),
            }) = parse(args).unwrap().command
            else {
                panic!()
            };
            fields.body()
        };
        assert!(body(&["--member", &lead.to_string()]).is_err());
        assert_eq!(
            body(&[
                "--member",
                &members[0].to_string(),
                "--member",
                &members[1].to_string()
            ])
            .unwrap(),
            json!({"name":"Team","coordinator_agent_id":lead,"member_ids":members})
        );
    }

    #[test]
    fn channel_output_is_limited_to_routing_and_status() {
        let summary = channel_summary(&json!({
            "name":"Ops", "notifications_enabled":true, "qr_content":"private",
            "auth_url":"private", "inbound_queue":{"items":["private"]},
            "feishu_options":{"notification_target":"both","members":["private"]}
        }));
        assert_eq!(summary["notification_target"], "both");
        assert_eq!(summary["notifications_enabled"], true);
        assert!(!summary.to_string().contains("private"));
    }
}
