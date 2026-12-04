use super::*;
use chrono::Utc;

async fn channel_test_state() -> (
    AppState,
    crate::domain::groups::ChatGroup,
    crate::domain::channels::Channel,
) {
    let (state, group, _) = group_test_state().await;
    let conversation = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("Bound conversation".into()),
            },
        )
        .await
        .unwrap();
    let created = crate::app::handlers::channels::create(
        axum::extract::State(state.clone()),
        axum::Json(crate::domain::channels::SaveChannelRequest {
            name: "WeChat".into(),
            group_id: group.id,
            conversation_id: conversation.id,
            enabled: true,
        }),
    )
    .await
    .unwrap()
    .0;
    let channel = state
        .store
        .update_channel(created.id, |c| {
            c.token = "private-token".into();
            c.context_token = "private-context".into();
            c.owner_id = "owner".into();
            c.bot_id = "bot".into();
            c.status = "connected".into();
            Ok(())
        })
        .await
        .unwrap();
    (state, group, channel)
}

fn channel_input(key: &str, text: &str) -> crate::domain::channels::ChannelInput {
    crate::domain::channels::ChannelInput {
        key: key.into(),
        text: text.into(),
        context_token: "private-context".into(),
        conversation_id: None,
        unsupported: false,
        run_id: None,
    }
}

#[tokio::test]
async fn channel_typing_tracks_only_subscribed_runs_and_stops_for_all_terminal_states() {
    use crate::app::agent_executor::{AgentRunEvent, AgentRunPhase};
    use crate::app::channels::typing::is_active;
    use crate::domain::AgentRunStatus;

    let (state, _, channel) = channel_test_state().await;
    let unrelated = state.run_manager.create(Uuid::new_v4()).unwrap();
    assert!(!is_active(&state, channel.id).await.unwrap());

    for status in [
        AgentRunStatus::Completed,
        AgentRunStatus::Failed,
        AgentRunStatus::Cancelled,
    ] {
        let registration = state.run_manager.create(channel.conversation_id).unwrap();
        assert!(is_active(&state, channel.id).await.unwrap());
        state.run_manager.record_event(
            registration.info.id,
            AgentRunEvent::Phase {
                phase: AgentRunPhase::WaitingForApproval,
                iteration: 1,
                call_id: None,
            },
        );
        assert!(!is_active(&state, channel.id).await.unwrap());
        state.run_manager.record_event(
            registration.info.id,
            AgentRunEvent::Phase {
                phase: AgentRunPhase::WaitingForModel,
                iteration: 1,
                call_id: None,
            },
        );
        assert!(is_active(&state, channel.id).await.unwrap());
        state.run_manager.finish(registration.info.id, status, None);
        assert!(!is_active(&state, channel.id).await.unwrap());
    }
    state
        .run_manager
        .finish(unrelated.info.id, AgentRunStatus::Completed, None);
}

#[tokio::test]
async fn channel_typing_follows_delegated_work_after_switching_conversations() {
    use crate::app::channels::typing::is_active;
    use crate::domain::{AgentRunStatus, groups::GroupDispatch};

    let (state, group, channel) = channel_test_state().await;
    let child = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("Child task".into()),
            },
        )
        .await
        .unwrap()
        .id;
    let dispatch = GroupDispatch {
        id: Uuid::new_v4(),
        group_id: group.id,
        conversation_id: channel.conversation_id,
        agent_id: group.member_ids[0],
        child_conversation_id: child,
        prompt: "delegated task".into(),
        attachments: vec![],
        direct: false,
        status: "queued".into(),
        outcome: None,
        report: None,
        run_id: None,
        coordinator_run_id: None,
        coordinator_error: None,
        child_user_message_id: None,
        phase: None,
        reported_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    state
        .store
        .insert_group_dispatch(dispatch.clone())
        .await
        .unwrap();
    assert!(is_active(&state, channel.id).await.unwrap());
    let registration = state.run_manager.create(child).unwrap();
    state
        .store
        .update_group_dispatch(dispatch.id, |d| {
            d.status = "running".into();
        })
        .await
        .unwrap();
    assert!(is_active(&state, channel.id).await.unwrap());

    let conversation = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("New conversation".into()),
            },
        )
        .await
        .unwrap();
    state
        .store
        .update_channel(channel.id, move |c| {
            c.conversation_id = conversation.id;
            Ok(())
        })
        .await
        .unwrap();
    assert!(is_active(&state, channel.id).await.unwrap());

    state
        .run_manager
        .finish(registration.info.id, AgentRunStatus::Completed, None);
    state
        .store
        .update_group_dispatch(dispatch.id, |d| {
            d.status = "replied".into();
        })
        .await
        .unwrap();
    assert!(is_active(&state, channel.id).await.unwrap());
    state
        .store
        .update_group_dispatch(dispatch.id, |d| {
            d.status = "done".into();
        })
        .await
        .unwrap();
    assert!(!is_active(&state, channel.id).await.unwrap());
}

#[tokio::test]
async fn channel_messages_reuse_coordinator_and_member_routing_and_deduplicate() {
    let (state, group, channel) = channel_test_state().await;
    let input = channel_input("first", "ordinary message");
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor1".into(),
            vec![input.clone(), input.clone()],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    let rows = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let run = state
        .run_manager
        .wait_for_terminal(rows[0].run_id.unwrap())
        .await
        .unwrap();
    assert_eq!(run.agent_id, Some(group.coordinator_agent_id));
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor2".into(),
            vec![input],
        )
        .await
        .unwrap();
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    let member = state.store.get_agent(group.member_ids[0]).await.unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor3".into(),
            vec![channel_input(
                "second",
                &format!("@{} direct message", member.name),
            )],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    let rows = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    state
        .run_manager
        .wait_for_terminal(rows[0].run_id.unwrap())
        .await
        .unwrap();
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert_eq!(
        history.iter().filter(|m| m.role == ChatRole::User).count(),
        2
    );
    assert!(history.iter().any(|m| m.role == ChatRole::Assistant
        && m.agent_id == member.id
        && m.content.contains("reply by")));
}

#[tokio::test]
async fn channel_switch_keeps_busy_messages_on_the_original_conversation() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    let inputs = vec![
        channel_input("queued", "queued old message"),
        channel_input("new", "/new New topic"),
        channel_input("new-text", "message in new topic"),
    ];
    state
        .store
        .receive_channel_inputs(channel.id, channel.token.clone(), "cursor".into(), inputs)
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    let current = state.store.get_channel(channel.id).await.unwrap();
    assert_ne!(current.conversation_id, channel.conversation_id);
    let rows = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .find(|i| i.key == "queued")
            .unwrap()
            .conversation_id,
        Some(channel.conversation_id)
    );
    let new_run = rows
        .iter()
        .find(|i| i.key == "new-text")
        .unwrap()
        .run_id
        .unwrap();
    state.run_manager.wait_for_terminal(new_run).await.unwrap();
    let new_history = state
        .store
        .read_conversation_messages(current.conversation_id)
        .await
        .unwrap();
    assert!(
        new_history
            .iter()
            .any(|m| m.content == "message in new topic")
    );
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
    drop(registration);
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    let rows = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    state
        .run_manager
        .wait_for_terminal(
            rows.iter()
                .find(|i| i.key == "queued")
                .unwrap()
                .run_id
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        state
            .store
            .read_conversation_messages(channel.conversation_id)
            .await
            .unwrap()
            .iter()
            .any(|m| m.content == "queued old message")
    );
}

#[tokio::test]
async fn channel_captures_late_replies_once_and_does_not_expose_reasoning_or_tools() {
    let (state, group, channel) = channel_test_state().await;
    let other = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("Other".into()),
            },
        )
        .await
        .unwrap();
    state
        .store
        .update_channel(channel.id, move |c| {
            c.conversation_id = other.id;
            Ok(())
        })
        .await
        .unwrap();
    let mut streaming = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "# public answer\n\n**重点**\n\n- 下一步".into(),
    );
    streaming.status = crate::domain::ChatMessageStatus::Streaming;
    streaming.reasoning_content = Some("SECRET_REASONING".into());
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[streaming.clone()])
        .await
        .unwrap();
    let mut tool = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "SECRET_TOOL".into(),
    );
    tool.tool_calls = Some(json!([{"id":"call"}]));
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[tool])
        .await
        .unwrap();
    state
        .store
        .capture_channel_replies(channel.id)
        .await
        .unwrap();
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .is_none()
    );
    streaming.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .upsert_conversation_message(channel.conversation_id, streaming)
        .await
        .unwrap();
    state
        .store
        .capture_channel_replies(channel.id)
        .await
        .unwrap();
    state
        .store
        .capture_channel_replies(channel.id)
        .await
        .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.text.contains("Bound conversation"));
    assert!(delivery.text.contains("public answer"));
    assert!(
        delivery
            .text
            .contains("【public answer】\n\n「重点」\n\n• 下一步")
    );
    assert!(delivery.text.starts_with("💬 Bound conversation\n🤖 "));
    assert!(
        state
            .store
            .read_conversation_messages(channel.conversation_id)
            .await
            .unwrap()
            .iter()
            .any(|m| m.content == "# public answer\n\n**重点**\n\n- 下一步")
    );
    assert!(!delivery.text.contains("SECRET"));
    state
        .store
        .finish_channel_delivery(channel.id, delivery.id, true)
        .await
        .unwrap();
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn channel_recovery_does_not_repeat_started_work_and_filters_stale_credentials() {
    let (state, _, channel) = channel_test_state().await;
    state
        .store
        .receive_channel_inputs(
            channel.id,
            "stale-token".into(),
            "wrong".into(),
            vec![channel_input("stale", "not accepted")],
        )
        .await
        .unwrap();
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    let input = channel_input("interrupted", "do something");
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "accepted".into(),
            vec![input.clone()],
        )
        .await
        .unwrap();
    state
        .store
        .resolve_channel_input(channel.id, input.clone(), "processing")
        .await
        .unwrap();
    state.store.recover_channel_inputs().await.unwrap();
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .unwrap()
            .text
            .contains("重启")
    );
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "duplicate".into(),
            vec![input],
        )
        .await
        .unwrap();
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    let response = crate::app::handlers::channels::list(axum::extract::State(state.clone()))
        .await
        .unwrap();
    let public = serde_json::to_string(&response.0).unwrap();
    for secret in [
        "private-token",
        "private-context",
        "owner",
        "bot_id",
        "sync_cursor",
    ] {
        assert!(!public.contains(secret), "{secret}");
    }
}

#[tokio::test]
async fn channel_disconnect_survives_deleted_binding_and_preserves_chat_history() {
    let (state, group, channel) = channel_test_state().await;
    state
        .store
        .queue_channel_text(
            channel.id,
            "notice".into(),
            "queued".into(),
            "context".into(),
        )
        .await
        .unwrap();
    state.store.delete_group(group.id).await.unwrap();
    state
        .store
        .reset_channel_connection(channel.id)
        .await
        .unwrap();
    let c = state.store.get_channel(channel.id).await.unwrap();
    assert!(c.token.is_empty());
    assert!(c.owner_id.is_empty());
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (0, 0)
    );
    let response = crate::app::handlers::channels::response(&state, c)
        .await
        .unwrap();
    assert!(!response.binding_valid);
}

#[tokio::test]
async fn channel_keeps_active_old_tasks_then_retires_their_subscription() {
    let (state, group, channel) = channel_test_state().await;
    let other = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("New topic".into()),
            },
        )
        .await
        .unwrap();
    state
        .store
        .update_channel(channel.id, move |c| {
            c.conversation_id = other.id;
            Ok(())
        })
        .await
        .unwrap();
    let mut pending = channel_input("old-pending", "old work");
    pending.conversation_id = Some(channel.conversation_id);
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![pending.clone()],
        )
        .await
        .unwrap();
    state
        .store
        .prune_channel_subscriptions(channel.id, vec![])
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .channel_subscription_ids(channel.id)
            .await
            .unwrap()
            .len(),
        2
    );
    state
        .store
        .resolve_channel_input(channel.id, pending, "done")
        .await
        .unwrap();
    state
        .store
        .prune_channel_subscriptions(channel.id, vec![channel.conversation_id])
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .channel_subscription_ids(channel.id)
            .await
            .unwrap()
            .len(),
        2
    );
    state
        .store
        .prune_channel_subscriptions(channel.id, vec![])
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .channel_subscription_ids(channel.id)
            .await
            .unwrap(),
        vec![other.id]
    );
}

#[tokio::test]
async fn channel_login_races_cannot_restore_disconnected_credentials() {
    let (state, _, channel) = channel_test_state().await;
    let login_id = Uuid::new_v4();
    state
        .store
        .update_channel(channel.id, move |c| {
            c.login = Some(crate::domain::channels::ChannelLogin {
                id: login_id,
                qrcode: "qr".into(),
                qr_content: "qr-content".into(),
                base_url: crate::domain::channels::default_base_url(),
                status: "waiting".into(),
                pin: None,
                expires_at: Utc::now() + chrono::Duration::minutes(5),
            });
            Ok(())
        })
        .await
        .unwrap();
    state
        .store
        .queue_channel_text(
            channel.id,
            "pending".into(),
            "keep this".into(),
            "context".into(),
        )
        .await
        .unwrap();
    state
        .store
        .confirm_channel_login(
            channel.id,
            login_id,
            "new-token".into(),
            "owner".into(),
            "bot".into(),
            crate::domain::channels::default_base_url(),
        )
        .await
        .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
    state
        .store
        .reset_channel_connection(channel.id)
        .await
        .unwrap();
    state
        .store
        .confirm_channel_login(
            channel.id,
            login_id,
            "stale-token".into(),
            "owner".into(),
            "bot".into(),
            crate::domain::channels::default_base_url(),
        )
        .await
        .unwrap();
    assert!(
        state
            .store
            .get_channel(channel.id)
            .await
            .unwrap()
            .token
            .is_empty()
    );
}

#[tokio::test]
async fn channel_approvals_are_limited_to_the_bound_conversation() {
    let (state, group, channel) = channel_test_state().await;
    let other = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let make_approval = |id: &str, conversation: Uuid| crate::domain::PendingApproval {
        approval_id: id.into(),
        agent_id: group.coordinator_agent_id,
        conversation_id: conversation,
        tool_call_id: format!("call-{id}"),
        command: "echo approved".into(),
        cwd: None,
        runtime: "terminal".into(),
        permission: "request_approval".into(),
        justification: None,
        background: false,
    };
    let owned = state
        .approval_manager
        .register(make_approval("owned", channel.conversation_id));
    let unrelated = state
        .approval_manager
        .register(make_approval("unrelated", other.id));
    assert!(
        crate::app::channels::commands::control(&state, &channel, "/approve unrelated")
            .await
            .is_err()
    );
    let list = crate::app::channels::commands::control(&state, &channel, "/approvals")
        .await
        .unwrap()
        .unwrap();
    assert!(list.contains("owned"));
    assert!(!list.contains("unrelated"));
    crate::app::channels::commands::control(&state, &channel, "/approve owned")
        .await
        .unwrap();
    assert_eq!(
        owned.await.unwrap(),
        crate::domain::ApprovalDecision::Approve
    );
    assert_eq!(
        state
            .approval_manager
            .pending_for_conversations(&[other.id])
            .len(),
        1
    );
    state.approval_manager.cancel("unrelated");
    drop(unrelated);
}
