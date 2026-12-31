use super::*;
use chrono::Utc;

pub(in crate::app) async fn channel_test_state() -> (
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
            kind: None,
            name: "WeChat".into(),
            agent_id: None,
            group_id: Some(group.id),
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

fn write_valid_png(path: &std::path::Path) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let bytes = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
        .unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn channel_screenshot_is_available_to_t3_with_a_text_only_model() {
    use crate::domain::{
        ImageSource,
        channels::{ChannelMedia, MediaKind},
    };
    let (state, group, channel) = channel_test_state().await;
    let agent = group.coordinator_agent_id;
    let mut tools = state.store.read_agent_tools_config(agent).await.unwrap();
    tools.coding_agent.enabled = true;
    tools.coding_agent.mcp_server_id = Some(Uuid::new_v4());
    state
        .store
        .update_agent_tools_config(agent, tools)
        .await
        .unwrap();
    let dir = state
        .store
        .terminal_workspace_dir
        .join("media/inbound")
        .join(channel.id.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("screen.png");
    write_valid_png(&path);
    let media = ChannelMedia {
        path: path.to_string_lossy().into_owned(),
        kind: MediaKind::Image,
    };
    let request =
        crate::app::channels::commands::request(&state, &channel, "按图修改", &[media], None)
            .await
            .unwrap();
    let prepared = chat::prepare_chat(
        &state,
        channel.conversation_id,
        &request.content,
        &request.attachments,
        request.thinking_level,
        None,
    )
    .await
    .unwrap();
    assert!(
        prepared
            .messages_for_llm
            .last()
            .unwrap()
            .attachments
            .is_empty()
    );
    let user = prepared.user_message;
    state
        .store
        .append_conversation_messages(channel.conversation_id, std::slice::from_ref(&user))
        .await
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let saved = state
        .store
        .delegation_attachments(channel.conversation_id, user.id)
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert!(matches!(&saved[0].source, ImageSource::Base64 { data } if !data.is_empty()));
}

fn channel_input(key: &str, text: &str) -> crate::domain::channels::ChannelInput {
    crate::domain::channels::ChannelInput {
        key: key.into(),
        reply_to_id: key.into(),
        text: text.into(),
        context_token: "private-context".into(),
        conversation_id: None,
        unsupported: false,
        attachments: Vec::new(),
        quote: None,
        run_id: None,
        queued_notice_sent: false,
    }
}

// Give storage-level reply tests the same user-message boundary as a real channel run.
async fn wechat_turn(
    state: &AppState,
    channel: &crate::domain::channels::Channel,
    agent: Uuid,
    key: &str,
) -> (crate::domain::channels::ChannelInput, Uuid) {
    let mut inbound = channel_input(key, "微信问题");
    inbound.conversation_id = Some(channel.conversation_id);
    let user = crate::app::groups::message(
        channel.conversation_id,
        agent,
        ChatRole::User,
        inbound.text.clone(),
    );
    let id = user.id;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[user])
        .await
        .unwrap();
    (inbound, id)
}

#[tokio::test]
async fn channel_input_queue_only_exposes_ordered_pending_messages() {
    let (state, _, channel) = channel_test_state().await;
    let running = channel_input("running", "already running");
    let mut pending = channel_input("pending", "  first\n queued  ");
    pending.conversation_id = Some(channel.conversation_id);
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![running.clone(), pending],
        )
        .await
        .unwrap();
    state
        .store
        .resolve_channel_input(channel.id, running, "running")
        .await
        .unwrap();

    let queue = state
        .store
        .channel_input_queue(channel.id, 10)
        .await
        .unwrap();
    assert_eq!(queue.total, 1);
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.items[0].key, "pending");
    assert_eq!(
        queue.items[0].conversation_id,
        Some(channel.conversation_id)
    );
    assert_eq!(queue.items[0].preview, "first queued");
    assert_eq!(queue.items[0].attachment_count, 0);
}

#[tokio::test]
async fn running_channel_keeps_follow_up_queued_and_acknowledges_it_once() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("follow-up", "check the second case")],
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
    assert_eq!(rows[0].key, "follow-up");
    assert_eq!(rows[0].conversation_id, Some(channel.conversation_id));
    assert!(rows[0].queued_notice_sent);
    assert!(rows[0].run_id.is_none());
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
    assert_eq!(delivery.id, "queued:follow-up:0");
    assert!(delivery.text.contains("消息已排队"));
    assert!(delivery.text.contains("/引导"));
    assert!(delivery.text.contains("/guide"));

    // The same pending row must not send another acknowledgement while the
    // original task is still running. The second poll still has to release its
    // atomic claim so `/引导` and the web queue can select the row.
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
    let rows = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "follow-up");

    // Once the active task ends, the next inbox poll starts the queued message
    // without requiring another WeChat message or a restarted channel worker.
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
    assert_eq!(rows.len(), 1);
    let queued_run = rows[0].run_id.expect("queued message starts a new run");
    state
        .run_manager
        .wait_for_terminal(queued_run)
        .await
        .unwrap();
    assert!(
        state
            .store
            .read_conversation_messages(channel.conversation_id)
            .await
            .unwrap()
            .iter()
            .any(|message| message.content == "check the second case")
    );
}

#[tokio::test]
async fn queued_message_stays_guideable_after_repeated_inbox_polls() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "queued-cursor".into(),
            vec![channel_input("thanks", "谢谢")],
        )
        .await
        .unwrap();

    // The first poll sends the queue acknowledgement. Subsequent polls used to
    // claim the row and return early, making it invisible to `/引导` and the
    // normal worker after the active task completed.
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "guide-cursor".into(),
            vec![channel_input("guide", "/引导 ＃1")],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty(),
        "the guided queue item must not remain pending"
    );
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(history.iter().any(|message| message.content == "谢谢"));
    let subscription = state
        .run_manager
        .subscribe(registration.info.id, 0)
        .unwrap();
    assert!(subscription.replay.iter().any(|event| {
        matches!(
            &event.event,
            crate::app::agent_executor::AgentRunEvent::User(message)
                if message.content == "谢谢"
        )
    }));
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn guidance_without_a_running_task_becomes_an_ordinary_message() {
    let (state, _, channel) = channel_test_state().await;
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("guide", "/引导 继续检查这个场景")],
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
    assert_eq!(rows[0].text, "继续检查这个场景");
    let run_id = rows[0].run_id.expect("ordinary message starts a run");
    state.run_manager.wait_for_terminal(run_id).await.unwrap();

    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.content == "继续检查这个场景")
    );
}

#[tokio::test]
async fn guidance_while_running_reaches_the_active_task_instead_of_the_queue() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("guide", "/guide focus on the failing test")],
        )
        .await
        .unwrap();

    crate::app::channels::process_inbox(&state, channel.id)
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
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.content == "focus on the failing test")
    );
    let subscription = state
        .run_manager
        .subscribe(registration.info.id, 0)
        .unwrap();
    assert!(subscription.replay.iter().any(|event| {
        matches!(
            &event.event,
            crate::app::agent_executor::AgentRunEvent::User(message)
                if message.content == "focus on the failing test"
        )
    }));
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivery.id, "guide:guide:0");
    assert!(delivery.text.contains("已引导当前任务"));
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn bare_guidance_promotes_the_oldest_queued_message_into_the_active_run() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![
                channel_input("queued", "also check the second case"),
                channel_input("guide", "/引导"),
            ],
        )
        .await
        .unwrap();

    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty(),
        "the promoted queue item must not also remain queued"
    );
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.content == "also check the second case")
    );
    let subscription = state
        .run_manager
        .subscribe(registration.info.id, 0)
        .unwrap();
    assert!(subscription.replay.iter().any(|event| {
        matches!(
            &event.event,
            crate::app::agent_executor::AgentRunEvent::User(message)
                if message.content == "also check the second case"
        )
    }));
    let mut deliveries = Vec::new();
    while let Some(delivery) = state.store.next_channel_delivery(channel.id).await.unwrap() {
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id.clone(), true)
            .await
            .unwrap();
        deliveries.push(delivery);
    }
    assert_eq!(
        deliveries
            .iter()
            .filter(|delivery| delivery.id.starts_with("queued:"))
            .count(),
        1
    );
    assert!(deliveries.iter().any(|delivery| {
        delivery.id.starts_with("guide-queue:")
            && delivery.text.contains("已引导排队消息")
            && delivery.text.contains("also check the second case")
    }));
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn queue_listing_and_numbered_guidance_select_the_requested_message() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![
                channel_input("first", "first queued"),
                channel_input("second", "second queued"),
                channel_input("queue", "/queue"),
                channel_input("guide", "/引导 ＃2"),
            ],
        )
        .await
        .unwrap();

    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    let remaining = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].key, "first");
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.content == "second queued")
    );
    assert!(
        !history
            .iter()
            .any(|message| message.content == "first queued")
    );

    let mut deliveries = Vec::new();
    while let Some(delivery) = state.store.next_channel_delivery(channel.id).await.unwrap() {
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id.clone(), true)
            .await
            .unwrap();
        deliveries.push(delivery);
        if deliveries.len() >= 10 {
            break;
        }
    }
    assert!(deliveries.iter().any(|delivery| {
        delivery.text.contains("排队消息 · 2 条")
            && delivery.text.contains("first queued")
            && delivery.text.contains("second queued")
    }));
    assert!(
        deliveries
            .iter()
            .any(|delivery| { delivery.text.contains("已引导排队消息：second queued") })
    );
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn web_queue_steer_action_reuses_running_guidance_and_removes_the_item() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("queued", "also check the deployment")],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    let response = crate::app::handlers::channels::steer_inbound(
        axum::extract::State(state.clone()),
        axum::extract::Path((channel.id, "queued".to_string())),
    )
    .await
    .unwrap()
    .0;
    assert!(response.inbound_queue.items.is_empty());
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.content == "also check the deployment")
    );
    let subscription = state
        .run_manager
        .subscribe(registration.info.id, 0)
        .unwrap();
    assert!(subscription.replay.iter().any(|event| {
        matches!(
            &event.event,
            crate::app::agent_executor::AgentRunEvent::User(message)
                if message.content == "also check the deployment"
        )
    }));
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn web_queue_remove_action_cancels_the_pending_item() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("queued", "do not run this")],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    let response = crate::app::handlers::channels::remove_inbound(
        axum::extract::State(state.clone()),
        axum::extract::Path((channel.id, "queued".to_string())),
    )
    .await
    .unwrap()
    .0;
    assert!(response.inbound_queue.items.is_empty());
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    assert!(
        !history
            .iter()
            .any(|message| message.content == "do not run this")
    );
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn slash_remove_cancels_the_selected_queued_message() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![
                channel_input("first", "keep this queued"),
                channel_input("second", "remove this queued"),
                channel_input("remove", "/删除 ＃2"),
            ],
        )
        .await
        .unwrap();

    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();

    let remaining = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].key, "first");
    let mut reply = None;
    while let Some(delivery) = state.store.next_channel_delivery(channel.id).await.unwrap() {
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id.clone(), true)
            .await
            .unwrap();
        if delivery.text.contains("已移除排队消息 #2") {
            reply = Some(delivery);
            break;
        }
    }
    assert!(reply.is_some());
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
}

#[tokio::test]
async fn bare_guidance_without_queued_messages_reports_the_empty_queue() {
    let (state, _, channel) = channel_test_state().await;
    let registration = state.run_manager.create(channel.conversation_id).unwrap();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("guide", "/guide")],
        )
        .await
        .unwrap();

    crate::app::channels::process_inbox(&state, channel.id)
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
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.text.contains("当前没有排队消息可引导"));
    state.run_manager.finish(
        registration.info.id,
        crate::domain::AgentRunStatus::Completed,
        None,
    );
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
    let (inbound, user) = wechat_turn(&state, &channel, group.coordinator_agent_id, "late").await;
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
        .capture_channel_turn(&channel, &inbound, user, Default::default())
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
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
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
    let (state, group, channel) = channel_test_state().await;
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
    let mut input = channel_input("interrupted", "do something");
    input.conversation_id = Some(channel.conversation_id);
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
    let interruption = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(interruption.text.contains("重启"));
    state
        .store
        .finish_channel_delivery(channel.id, interruption.id, true)
        .await
        .unwrap();

    let mut reply = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "reply after restart".into(),
    );
    reply.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[reply])
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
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
async fn channel_recovery_restores_claimed_queue_messages_to_pending() {
    let (state, _, channel) = channel_test_state().await;
    let input = channel_input("claimed", "still waiting");
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "accepted".into(),
            vec![input],
        )
        .await
        .unwrap();

    assert!(
        state
            .store
            .claim_pending_channel_input(channel.id, "claimed".into())
            .await
            .unwrap()
            .is_some()
    );
    let queued = state.store.queued_channel_inputs(channel.id).await.unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].key, "claimed");

    state.store.recover_channel_inputs().await.unwrap();

    let pending = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].key, "claimed");
    assert_eq!(pending[0].text, "still waiting");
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
async fn stale_channel_claims_return_to_the_queue_but_fresh_claims_are_leased() {
    let (state, _, channel) = channel_test_state().await;
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "accepted".into(),
            vec![channel_input("leased", "still waiting")],
        )
        .await
        .unwrap();

    assert!(
        state
            .store
            .claim_pending_channel_input(channel.id, "leased".into())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        state
            .store
            .pending_channel_inputs(channel.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state
            .store
            .reclaim_stale_channel_inputs(channel.id, 30)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        state
            .store
            .reclaim_stale_channel_inputs(channel.id, 0)
            .await
            .unwrap(),
        1
    );

    let pending = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].key, "leased");
    assert_eq!(pending[0].text, "still waiting");
}

#[tokio::test]
async fn session_pauses_defer_delivery_without_spending_retry_attempts() {
    let (state, _, channel) = channel_test_state().await;
    state
        .store
        .queue_channel_text(
            channel.id,
            "paused-delivery".into(),
            "retry after the session resumes".into(),
            "private-context".into(),
        )
        .await
        .unwrap();

    for _ in 0..5 {
        state
            .store
            .defer_channel_delivery(channel.id, "paused-delivery:0".into())
            .await
            .unwrap();
    }
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivery.id, "paused-delivery:0");

    // A later ordinary failure consumes only this one attempt, not the five
    // temporary pauses above.
    let failed = state
        .store
        .finish_channel_delivery(channel.id, delivery.id, false)
        .await
        .unwrap();
    assert!(!failed);
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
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
                bind_owner_mode: "self".into(),
                bot_spam_ticket: None,
                ticket_expires_at: None,
                auth_url: None,
                auth_status: None,
                verify_pin: false,
                qr_refresh_count: 0,
                auth_refresh_count: 0,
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
async fn extension_commands_list_enabled_items_and_reject_chinese_aliases() {
    let (state, _, channel) = channel_test_state().await;
    let help = crate::app::channels::commands::control(&state, &channel, "/帮助")
        .await
        .unwrap()
        .unwrap();
    assert!(help.contains("WeiAgent 指令卡"));
    assert!(help.contains("「/queue」「/排队」"));
    assert!(help.contains("扩展（仅英文）"));

    for command in ["/skill", "/mcp", "/tool"] {
        let listing = crate::app::channels::commands::control(&state, &channel, command)
            .await
            .unwrap()
            .unwrap();
        assert!(listing.contains("已启用"), "{command}: {listing}");
        assert!(listing.contains("此命令仅支持英文"), "{command}: {listing}");
    }

    let shortcuts = crate::app::channels::commands::control(&state, &channel, "/shortcuts")
        .await
        .unwrap()
        .unwrap();
    assert!(shortcuts.contains("快捷项") || shortcuts.contains("当前没有已启用"));
    assert!(shortcuts.contains("仅支持英文"), "{shortcuts}");

    for chinese in ["/技能", "/MCP服务", "/工具"] {
        assert!(
            crate::app::channels::commands::control(&state, &channel, chinese)
                .await
                .is_err(),
            "{chinese}"
        );
    }
}

#[tokio::test]
async fn english_tool_shortcut_selection_produces_web_shortcut_metadata() {
    let (state, _, channel) = channel_test_state().await;
    let request = crate::app::channels::commands::request(
        &state,
        &channel,
        "/tool #1 查一下最新资料",
        &[],
        None,
    )
    .await
    .unwrap();
    assert!(
        request
            .content
            .starts_with("请优先帮我使用「网络搜索」工具。")
    );
    assert!(request.content.ends_with("查一下最新资料"));
    assert_eq!(
        request.shortcut_actions,
        vec![crate::domain::ChatShortcutAction {
            coding: None,
            kind: crate::domain::ChatShortcutKind::BuiltinTool,
            id: "web_search".into(),
            name: "网络搜索".into(),
        }]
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

#[tokio::test]
async fn no_local_size_ceiling_so_a_60mb_file_is_queued_as_media() {
    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(
        &state,
        &channel,
        group.coordinator_agent_id,
        "7536082586269357577",
    )
    .await;
    let attachments = state.store.terminal_workspace_dir.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let huge = std::fs::File::create(attachments.join("huge.bin")).unwrap();
    huge.set_len(60 * 1024 * 1024).unwrap();
    drop(huge);

    let mut message = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "[[file:attachments/huge.bin]]".into(),
    );
    message.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[message])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();

    let huge = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    let media = huge.media.as_ref().unwrap();
    assert_eq!(media.kind, crate::domain::channels::MediaKind::File);
    assert!(media.path.ends_with("attachments/huge.bin"));
}

#[tokio::test]
async fn captures_media_reply_quotes_the_inbound_message_and_skips_outside_files() {
    use crate::domain::channels::MediaKind;

    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(
        &state,
        &channel,
        group.coordinator_agent_id,
        "7536082586269357576",
    )
    .await;
    state
        .store
        .update_channel(channel.id, |channel| {
            channel.context_token = "newer-channel-context".into();
            Ok(())
        })
        .await
        .unwrap();

    let attachments = state.store.terminal_workspace_dir.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    write_valid_png(&attachments.join("chart.png"));
    std::fs::write(attachments.join("report.html"), b"<html></html>").unwrap();
    let huge = std::fs::File::create(attachments.join("huge.bin")).unwrap();
    huge.set_len(60 * 1024 * 1024).unwrap();
    drop(huge);

    let mut message = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "报告好了 ![走势](attachments/chart.png)\n\n[[file:attachments/report.html]]\n\n[[image:/etc/hosts]]\n\n[[file:attachments/huge.bin]]"
            .into(),
    );
    message.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[message])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();

    let text = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(text.text.contains("报告好了"));
    assert!(!text.text.contains("chart.png"));
    assert_eq!(text.quote, "7536082586269357576");
    assert_eq!(text.context_token, "private-context");
    assert!(text.media.is_none());
    state
        .store
        .finish_channel_delivery(channel.id, text.id, true)
        .await
        .unwrap();

    let image = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    let image_media = image.media.as_ref().unwrap();
    assert_eq!(image_media.kind, MediaKind::Image);
    assert!(image_media.path.ends_with("attachments/chart.png"));
    assert!(image.quote.is_empty());
    state
        .store
        .finish_channel_delivery(channel.id, image.id, true)
        .await
        .unwrap();

    let file = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    let file_media = file.media.as_ref().unwrap();
    assert_eq!(file_media.kind, MediaKind::File);
    assert!(file_media.path.ends_with("attachments/report.html"));
    state
        .store
        .finish_channel_delivery(channel.id, file.id, true)
        .await
        .unwrap();

    let notice = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(notice.media.is_none());
    assert!(notice.text.contains("没能发出"));
    assert!(notice.text.contains("另有 1 个附件超过单条最多 3 个的上限"));
    assert!(!notice.text.contains("huge.bin"));
    state
        .store
        .finish_channel_delivery(channel.id, notice.id, true)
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
async fn wechat_only_delivers_its_own_turn_when_web_messages_interleave() {
    let (state, _, channel) = channel_test_state().await;
    let web_turn = || async {
        let run = crate::app::handlers::conversations::start_message_run(
            state.clone(),
            channel.conversation_id,
            crate::app::groups::request("web question".into()),
        )
        .await
        .unwrap();
        state.run_manager.wait_for_terminal(run.id).await.unwrap();
    };
    web_turn().await;
    let mut input = channel_input("7536082586269357575", "wechat question");
    input.context_token = "original-context".into();
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![input],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, channel.id)
        .await
        .unwrap();
    let inputs = state
        .store
        .pending_channel_inputs(channel.id)
        .await
        .unwrap();
    let run = state
        .run_manager
        .wait_for_terminal(inputs[0].run_id.unwrap())
        .await
        .unwrap();
    // A web user can start the next turn before the inbox worker observes completion.
    web_turn().await;
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    let replies: Vec<_> = history
        .iter()
        .filter(|m| m.role == ChatRole::Assistant)
        .collect();
    assert_eq!(replies.len(), 3);
    let user = run.user_message_id.unwrap();
    assert_eq!(
        history.iter().find(|m| m.id == user).unwrap().content,
        "wechat question"
    );
    for _ in 0..2 {
        crate::app::channels::process_inbox(&state, channel.id)
            .await
            .unwrap();
    }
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
    assert_eq!(delivery.id, format!("reply:{}:0", replies[1].id));
    assert_eq!(delivery.quote, "7536082586269357575");
    assert_eq!(delivery.context_token, "original-context");
}

#[tokio::test]
async fn wechat_group_turn_includes_delegated_reports_and_coordinator_replies_once() {
    let (state, _, channel) = channel_test_state().await;
    let worker = crate::app::groups::start(state.clone());
    state
        .store
        .receive_channel_inputs(
            channel.id,
            channel.token.clone(),
            "cursor".into(),
            vec![channel_input("12345", "collaborate")],
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            crate::app::channels::process_inbox(&state, channel.id)
                .await
                .unwrap();
            if state
                .store
                .pending_channel_inputs(channel.id)
                .await
                .unwrap()
                .is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    let history = state
        .store
        .read_conversation_messages(channel.conversation_id)
        .await
        .unwrap();
    let replies = history.iter().filter(|m| {
        m.role == ChatRole::Assistant && m.tool_calls.is_none() && !m.content.is_empty()
    });
    let mut reports = 0;
    let mut summaries = 0;
    for (index, reply) in replies.enumerate() {
        let delivery = state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(delivery.id, format!("reply:{}:0", reply.id));
        assert_eq!(delivery.quote, if index == 0 { "12345" } else { "" });
        reports += usize::from(reply.content.starts_with("result from "));
        summaries += usize::from(reply.content.starts_with("coordinator processed "));
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id, true)
            .await
            .unwrap();
    }
    assert_eq!((reports, summaries), (2, 2));
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (0, 0)
    );
}

#[tokio::test]
async fn wechat_turn_without_output_cannot_claim_a_web_reply_or_attachment() {
    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(&state, &channel, group.coordinator_agent_id, "123").await;
    let id = channel.conversation_id;
    let agent = group.coordinator_agent_id;
    let web = crate::app::groups::message(id, agent, ChatRole::User, "web".into());
    let reply = crate::app::groups::message(
        id,
        agent,
        ChatRole::Assistant,
        "private [[file:attachments/web.txt]]".into(),
    );
    state
        .store
        .append_conversation_messages(id, &[web, reply])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (0, 0)
    );
}

#[tokio::test]
async fn wechat_quotes_only_the_first_reply_and_retains_the_turn_context() {
    let (state, group, channel) = channel_test_state().await;
    let (mut inbound, user) =
        wechat_turn(&state, &channel, group.coordinator_agent_id, "123").await;
    inbound.context_token = "run-inbound-context".into();
    for (name, quote) in [("first", "123"), ("later", "")] {
        let reply = crate::app::groups::message(
            channel.conversation_id,
            group.coordinator_agent_id,
            ChatRole::Assistant,
            name.into(),
        );
        state
            .store
            .append_conversation_messages(channel.conversation_id, &[reply])
            .await
            .unwrap();
        state
            .store
            .capture_channel_turn(&channel, &inbound, user, Default::default())
            .await
            .unwrap();
        let delivery = state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .unwrap();
        assert!(delivery.text.contains(name));
        assert_eq!(delivery.quote, quote);
        assert_eq!(delivery.context_token, "run-inbound-context");
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id, true)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn non_numeric_client_ids_are_not_sent_as_reply_quotes() {
    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(
        &state,
        &channel,
        group.coordinator_agent_id,
        "client-fallback",
    )
    .await;
    let mut reply = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "reply with fallback id".into(),
    );
    reply.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[reply])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.quote.is_empty());
}

#[tokio::test]
async fn long_reply_only_quotes_its_first_chunk() {
    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(
        &state,
        &channel,
        group.coordinator_agent_id,
        "7536082586269357574",
    )
    .await;
    let mut reply = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "长消息".repeat(20_000),
    );
    reply.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[reply])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();

    let first = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.quote, "7536082586269357574");
    state
        .store
        .finish_channel_delivery(channel.id, first.id, true)
        .await
        .unwrap();
    let second = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(second.text.starts_with("[2/"));
    assert!(second.quote.is_empty());
}

#[tokio::test]
async fn invalid_image_content_is_reported_instead_of_sent() {
    let (state, group, channel) = channel_test_state().await;
    let (inbound, user) = wechat_turn(&state, &channel, group.coordinator_agent_id, "image").await;
    let attachments = state.store.terminal_workspace_dir.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    std::fs::write(attachments.join("fake.png"), b"not really a png").unwrap();
    let mut reply = crate::app::groups::message(
        channel.conversation_id,
        group.coordinator_agent_id,
        ChatRole::Assistant,
        "[[image:attachments/fake.png]]".into(),
    );
    reply.status = crate::domain::ChatMessageStatus::Done;
    state
        .store
        .append_conversation_messages(channel.conversation_id, &[reply])
        .await
        .unwrap();
    state
        .store
        .capture_channel_turn(&channel, &inbound, user, Default::default())
        .await
        .unwrap();
    let notice = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(notice.media.is_none());
    assert!(notice.text.contains("fake.png"));
    assert!(notice.text.contains("不是有效图片"));
}

#[tokio::test]
async fn task_notice_sends_final_reply_media_and_ignores_markers_in_the_title() {
    use crate::domain::channels::MediaKind;
    let (mut state, group, channel) = channel_test_state().await;
    let root = &state.store.attachments_dir;
    write_valid_png(&root.join("chart.png"));
    std::fs::write(root.join("report.html"), "report").unwrap();
    std::fs::write(root.join("private.txt"), "not a deliverable").unwrap();
    let answer = "**报告好了**\n![走势](attachments/chart.png)\n[[file:attachments/report.html]]";
    state.llm_registry = Arc::new(MockLlmRegistry {
        client: Arc::new(ScriptedChatClient::new(vec![ChatCompletionOutput {
            content: answer.into(),
            reasoning_content: String::new(),
            openai_response_items: vec![],
            tool_calls: vec![],
            usage: Default::default(),
        }])),
    });
    let app = build_router(state.clone());
    let (_, task) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Weekly [[file:attachments/private.txt]]",
            "executor_agent_id": group.member_ids[0], "notify_channel_id": channel.id,
        })),
    )
    .await;
    let path = format!("/api/tasks/{}/runs", task["seq"]);
    let (status, run) = json_api_request(&app, "POST", &path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    tokio::time::timeout(Duration::from_secs(10), async {
        while state
            .store
            .channel_queue_counts(channel.id)
            .await
            .unwrap()
            .0
            == 0
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (3, 0)
    );
    for kind in [None, Some(MediaKind::Image), Some(MediaKind::File)] {
        let delivery = state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(delivery.context_token, channel.context_token);
        assert_eq!(delivery.media.as_ref().map(|m| m.kind), kind);
        if let Some(media) = delivery.media {
            assert!(delivery.text.is_empty());
            assert!(!media.path.ends_with("private.txt"));
        } else {
            assert!(delivery.text.contains("「报告好了」"));
            assert!(!delivery.text.contains("chart.png"));
            assert!(!delivery.text.contains("report.html"));
        }
        state
            .store
            .finish_channel_delivery(channel.id, delivery.id, true)
            .await
            .unwrap();
    }
    let (_, runs) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(runs[0]["output_preview"], answer);
}

#[tokio::test]
async fn attachment_only_task_results_report_skips_and_failures_cannot_upload() {
    let (state, _, channel) = channel_test_state().await;
    let store = &state.store;
    std::fs::write(store.attachments_dir.join("report.txt"), "report").unwrap();
    let marker = "[[file:attachments/report.txt]]";
    let answer = format!("{marker}\n[[file:attachments/missing.txt]]");
    store
        .queue_task_result(channel.id, Uuid::new_v4(), "files", &answer, true)
        .await
        .unwrap();
    let file = store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(file.media.unwrap().path.ends_with("report.txt"));
    store
        .finish_channel_delivery(channel.id, file.id, true)
        .await
        .unwrap();
    let skip = store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(skip.text.contains("missing.txt（找不到文件）"));
    store
        .finish_channel_delivery(channel.id, skip.id, true)
        .await
        .unwrap();
    store
        .queue_task_result(channel.id, Uuid::new_v4(), "error", marker, false)
        .await
        .unwrap();
    assert_eq!(
        store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
    let error = store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(error.media.is_none() && error.text.contains("执行未完成"));
}

#[tokio::test]
async fn task_result_queues_one_notice_when_the_reply_repeats_the_title() {
    let (state, group, channel) = channel_test_state().await;
    let agent = state.store.get_agent(group.member_ids[0]).await.unwrap();
    // GroupTestClient replies with this exact text for an ordinary agent run.
    let title = format!("reply by {}", agent.name);
    let app = build_router(state.clone());
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": title, "executor_agent_id": agent.id,
            "schedule": {
                "rule": {"kind": "interval", "seconds": 600},
                "enabled": false, "notify_channel_id": channel.id
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{task}");
    let path = format!("/api/tasks/{}/runs", task["seq"]);
    let (status, run) = json_api_request(&app, "POST", &path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    let delivery = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(item) = state.store.next_channel_delivery(channel.id).await.unwrap() {
                break item;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        state.store.channel_queue_counts(channel.id).await.unwrap(),
        (1, 0)
    );
    assert_eq!(
        delivery.id,
        format!("task-run:{}:0", run["id"].as_str().unwrap())
    );
    assert_eq!(
        delivery.text,
        format!("🤖 AI 执行完成\n\n标题：{title}\n\n执行结果：{title}")
    );
    let (_, runs) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert_eq!(runs[0]["output_preview"], title);
}

#[tokio::test]
async fn manual_task_persists_and_clears_its_result_channel_without_a_schedule() {
    let (state, group, channel) = channel_test_state().await;
    let app = build_router(state.clone());
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Manual review", "kind": "manual",
            "executor_agent_id": group.member_ids[0], "notify_channel_id": channel.id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{task}");
    assert!(task["schedule"].is_null());
    assert_eq!(task["notify_channel_id"], json!(channel.id));
    let path = format!("/api/tasks/{}", task["seq"]);
    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": Uuid::new_v4()})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, saved) = json_api_request(&app, "PATCH", &path, Some(json!({"notes":"Review"}))).await;
    assert_eq!(saved["notify_channel_id"], json!(channel.id));

    let (status, run) =
        json_api_request(&app, "POST", &format!("{path}/runs"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["notify_channel_id"], json!(channel.id));
    let delivery = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(item) = state.store.next_channel_delivery(channel.id).await.unwrap() {
                break item;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        delivery.id,
        format!("task-run:{}:0", run["id"].as_str().unwrap())
    );
    assert!(delivery.text.contains("Manual review"));

    let (status, cleared) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared["notify_channel_id"].is_null());
    let (_, run) = json_api_request(&app, "POST", &format!("{path}/runs"), Some(json!({}))).await;
    assert!(run["id"].is_string());
    assert!(run["notify_channel_id"].is_null());
}

#[tokio::test]
async fn cron_manual_run_only_notifies_the_selected_channel_and_can_clear_it() {
    let (state, group, channel) = channel_test_state().await;
    let mut other = channel.clone();
    other.id = Uuid::new_v4();
    other.bot_id = "other".into();
    let other = state.store.insert_channel(other).await.unwrap();
    let app = build_router(state.clone());
    let (status, task) = json_api_request(
        &app, "POST", "/api/cron",
        Some(json!({"agent_id": group.member_ids[0], "schedule": "0 8 * * *", "prompt": "private prompt"})),
    ).await;
    assert_eq!(status, StatusCode::OK);
    assert!(task["notify_channel_id"].is_null());
    let id = Uuid::parse_str(task["id"].as_str().unwrap()).unwrap();
    let path = format!("/api/cron/{id}");
    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": Uuid::new_v4()})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, saved) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": channel.id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["notify_channel_id"], json!(channel.id));
    let run = || async {
        let (status, _) = json_api_request(&app, "POST", &format!("{path}/run"), None).await;
        assert_eq!(status, StatusCode::OK);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let task = state.store.get_scheduled_task(id).await.unwrap();
                if task.active_execution_id.is_none() {
                    assert_eq!(task.last_status.as_deref(), Some("completed"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    };
    run().await;
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.text.contains("reply by"));
    assert!(!delivery.text.contains("private prompt"));
    assert_eq!(delivery.context_token, channel.context_token);
    assert!(
        state
            .store
            .next_channel_delivery(other.id)
            .await
            .unwrap()
            .is_none()
    );
    state
        .store
        .finish_channel_delivery(channel.id, delivery.id, true)
        .await
        .unwrap();

    let (status, cleared) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared["notify_channel_id"].is_null());
    run().await;
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state
            .store
            .next_channel_delivery(other.id)
            .await
            .unwrap()
            .is_none()
    );

    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"notify_channel_id": other.id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    state.store.delete_channel(other.id).await.unwrap();
    let task = state.store.get_scheduled_task(id).await.unwrap();
    assert_eq!(task.notify_channel_id, None);
    assert!(task.enabled);
}

#[tokio::test]
async fn cron_failures_respect_channel_changes_and_keep_diagnostics_private() {
    let (state, group, channel) = channel_test_state().await;
    let app = build_router(state.clone());
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/cron",
        Some(json!({
            "agent_id": group.member_ids[0], "schedule": "0 8 * * *",
            "prompt": "private prompt", "notify_channel_id": channel.id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = Uuid::parse_str(task["id"].as_str().unwrap()).unwrap();
    let claim = || async {
        let execution = Uuid::new_v4();
        let task = state
            .store
            .claim_scheduled_task_now(id, Utc::now(), execution)
            .await
            .unwrap()
            .unwrap();
        (task, execution)
    };
    let fail = async |task: crate::domain::ScheduledTask, execution| {
        state
            .store
            .fail_claimed_scheduled_task(
                &task,
                execution,
                task.next_run_at,
                "private diagnostic".into(),
            )
            .await
            .unwrap();
        let saved = state.store.get_scheduled_task(id).await.unwrap();
        assert!(saved.active_execution_id.is_none());
        assert_eq!(saved.last_error.as_deref(), Some("private diagnostic"));
    };

    let (task, execution) = claim().await;
    state
        .store
        .update_channel(channel.id, |c| {
            c.enabled = false;
            Ok(())
        })
        .await
        .unwrap();
    fail(task, execution).await;
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .is_none()
    );

    state
        .store
        .update_channel(channel.id, |c| {
            c.enabled = true;
            Ok(())
        })
        .await
        .unwrap();
    let (task, execution) = claim().await;
    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &format!("/api/cron/{id}"),
        Some(json!({"notify_channel_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    fail(task, execution).await;
    assert!(
        state
            .store
            .next_channel_delivery(channel.id)
            .await
            .unwrap()
            .is_none()
    );

    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &format!("/api/cron/{id}"),
        Some(json!({"notify_channel_id": channel.id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (task, execution) = claim().await;
    fail(task, execution).await;
    let delivery = state
        .store
        .next_channel_delivery(channel.id)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.text.contains("执行失败"));
    assert!(!delivery.text.contains("private"));
}

#[tokio::test]
async fn channel_bindings_require_one_target_and_a_conversation_owned_by_it() {
    use crate::app::handlers::channels::create;
    use crate::domain::channels::SaveChannelRequest;
    let (state, group, channel) = channel_test_state().await;
    let coordinator = group.coordinator_agent_id;
    let personal = state
        .store
        .create_conversation(
            coordinator,
            CreateConversationRequest {
                title: Some("Personal".into()),
            },
        )
        .await
        .unwrap();
    for (agent_id, group_id, conversation_id) in [
        (None, None, personal.id),
        (Some(coordinator), Some(group.id), channel.conversation_id),
        (Some(coordinator), None, channel.conversation_id),
        (Some(group.member_ids[0]), None, personal.id),
        (None, Some(group.id), personal.id),
    ] {
        let result = create(
            axum::extract::State(state.clone()),
            axum::Json(SaveChannelRequest {
                kind: None,
                name: "invalid".into(),
                agent_id,
                group_id,
                conversation_id,
                enabled: true,
            }),
        )
        .await;
        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }
    let response = create(axum::extract::State(state.clone()), axum::Json(serde_json::from_value(json!({
        "name": "Personal", "agent_id": coordinator, "conversation_id": personal.id, "enabled": true,
    })).unwrap())).await.unwrap().0;
    let output = serde_json::to_value(&response).unwrap();
    assert_eq!(output["agent_id"], coordinator.to_string());
    assert!(output.get("group_id").is_none());
    assert!(response.binding_valid);
    let direct = state.store.get_channel(response.id).await.unwrap();
    let sessions = crate::app::channels::commands::control(&state, &direct, "/sessions")
        .await
        .unwrap()
        .unwrap();
    assert!(sessions.contains("Personal"));
    assert!(!sessions.contains(&channel.conversation_id.to_string()));
    assert!(
        crate::app::channels::commands::control(
            &state,
            &direct,
            &format!("/switch {}", channel.conversation_id)
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn wechat_direct_binding_routes_messages_commands_and_notifications_to_one_agent() {
    use crate::app::{channels::commands, handlers::channels::update};
    use crate::domain::channels::{ChannelTarget, SaveChannelRequest};
    let (state, group, old) = channel_test_state().await;
    let agent_id = group.member_ids[0];
    let conversation = state
        .store
        .create_conversation(
            agent_id,
            CreateConversationRequest {
                title: Some("Direct".into()),
            },
        )
        .await
        .unwrap();
    let updated = update(
        axum::extract::State(state.clone()),
        axum::extract::Path(old.id),
        axum::Json(SaveChannelRequest {
            kind: Some(old.kind),
            name: old.name,
            agent_id: Some(agent_id),
            group_id: None,
            conversation_id: conversation.id,
            enabled: true,
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(updated.binding_valid && updated.connected && updated.group_name.is_none());
    assert_eq!(
        updated.agent_name.unwrap(),
        state.store.get_agent(agent_id).await.unwrap().name
    );
    let direct = state.store.get_channel(old.id).await.unwrap();
    assert_eq!(direct.target, ChannelTarget::Agent(agent_id));
    assert_eq!(direct.token, old.token);
    for (command, expected) in [
        ("/status", "智能体单聊"),
        ("/members", "单个智能体"),
        ("/new Another", "Another"),
    ] {
        assert!(
            commands::control(&state, &direct, command)
                .await
                .unwrap()
                .unwrap()
                .contains(expected)
        );
    }
    let new = state.store.get_channel(old.id).await.unwrap();
    assert_ne!(new.conversation_id, conversation.id);
    assert_eq!(
        state
            .store
            .channel_conversation_target(new.conversation_id)
            .await
            .unwrap(),
        Some(direct.target)
    );
    commands::control(&state, &new, &format!("/switch {}", conversation.id))
        .await
        .unwrap();
    let text = "@someone hello";
    state
        .store
        .receive_channel_inputs(
            old.id,
            old.token,
            "next".into(),
            vec![channel_input("direct", text)],
        )
        .await
        .unwrap();
    crate::app::channels::process_inbox(&state, old.id)
        .await
        .unwrap();
    let inputs = state.store.pending_channel_inputs(old.id).await.unwrap();
    let run = state
        .run_manager
        .wait_for_terminal(inputs[0].run_id.unwrap())
        .await
        .unwrap();
    assert_eq!(run.agent_id, Some(agent_id));
    assert_eq!(run.conversation_id, conversation.id);
    assert!(
        state
            .store
            .read_conversation_messages(conversation.id)
            .await
            .unwrap()
            .iter()
            .any(|m| m.content == text)
    );
    crate::app::channels::process_inbox(&state, old.id)
        .await
        .unwrap();
    assert!(
        state
            .store
            .next_channel_delivery(old.id)
            .await
            .unwrap()
            .is_some()
    );
    state
        .store
        .queue_task_result(old.id, Uuid::new_v4(), "Test", "done", true)
        .await
        .unwrap();
}

#[tokio::test]
async fn weixin_measures_the_ilink_body_and_keeps_long_replies_together() {
    use crate::domain::channels::delivery::{
        parts,
        weixin::{base_info, request_body, text_item},
    };
    let (_, _, c) = channel_test_state().await;
    let size = |i, s: &str| {
        let mut body = request_body(
            &c,
            &format!("reply:test:{i}"),
            &c.context_token,
            if i == 0 { "12345" } else { "" },
            text_item(s),
        );
        body["base_info"] = base_info();
        body.to_string().len()
    };
    let plan = |s: &str| parts(&c, "reply:test", s, "", "12345").unwrap();
    let exact = "x".repeat(150 * 1024 - size(0, ""));
    assert_eq!(plan(&exact), [exact.as_str()]);
    assert_eq!(plan(&format!("{exact}x")).len(), 2);
    let paragraph = "长消息🦞👨‍👩‍👧‍👦".repeat(2500);
    for sep in ["\n\n", "\n"] {
        let text = format!("{paragraph}{sep}{paragraph}");
        let messages = plan(&text);
        assert_eq!(messages.len(), 2);
        assert!(messages[0].ends_with(sep));
        assert_eq!(
            messages
                .iter()
                .map(|s| s.split_once('\n').unwrap().1)
                .collect::<String>(),
            text
        );
        for (i, part) in messages.iter().enumerate() {
            assert!(size(i, part) <= 150 * 1024);
        }
    }
}
