use super::*;
use crate::app::handlers::channels::{create, response};
use crate::domain::channels::SaveChannelRequest;

pub(super) async fn fixture() -> (AppState, Channel, Client) {
    let (state, group, wx) = crate::app::tests::channel_test_state().await;
    let channel = create(
        State(state.clone()),
        Json(SaveChannelRequest {
            kind: Some(ChannelKind::Feishu),
            agent_id: None,
            group_id: Some(group.id),
            conversation_id: wx.conversation_id,
            name: "Feishu".into(),
            enabled: true,
        }),
    )
    .await
    .unwrap()
    .0;
    let encrypted_secret = auth::seal(&state.store.data_dir, channel.id, "test-secret")
        .await
        .unwrap();
    let c = state
        .store
        .update_channel(channel.id, move |c| {
            c.status = "pending_binding".into();
            c.feishu = Some(FeishuConfig {
                app_id: "cli_test".into(),
                generation: Uuid::new_v4(),
                encrypted_secret,
                bot_open_id: "ou_bot".into(),
                tenant_key: String::new(),
                chat_id: String::new(),
                pair_hash: String::new(),
                pair_until: 0,
                attempts_left: 0,
                options: FeishuOptions {
                    approvals: true,
                    notifications: true,
                    sessions: true,
                    shortcuts: true,
                    ..Default::default()
                },
            });
            Ok(())
        })
        .await
        .unwrap();
    (state, c, Client::new().unwrap())
}

pub(super) fn event(key: &str, text: &str) -> Value {
    json!({"header":{"app_id":"cli_test","tenant_key":"tenant","event_type":"im.message.receive_v1"},"event":{
        "sender":{"sender_id":{"open_id":"ou_owner"},"sender_type":"user"},
        "message":{"message_id":key,"chat_id":"oc_dm","chat_type":"p2p","message_type":"text","content":json!({"text":text}).to_string()}
    }})
}

pub(super) async fn bind(state: &AppState, c: &Channel, client: &Client) -> Channel {
    let code = pair(State(state.clone()), Path(c.id)).await.unwrap().0.code;
    let generation = c.feishu.as_ref().unwrap().generation;
    client
        .event(
            state,
            c.id,
            generation,
            event("om_bind", &format!("/bind {code}")),
        )
        .await
        .unwrap();
    let c = state.store.get_channel(c.id).await.unwrap();
    assert!(c.bound());
    let notice = state
        .store
        .next_channel_delivery(c.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice.context_token, "oc_dm");
    state
        .store
        .finish_channel_delivery(c.id, notice.id, true)
        .await
        .unwrap();
    c
}

#[tokio::test]
async fn encrypted_credentials_are_scoped_and_not_exposed() {
    let (state, c, _) = fixture().await;
    let f = c.feishu.as_ref().unwrap();
    assert_eq!(
        auth::open(&state.store.data_dir, c.id, &f.encrypted_secret)
            .await
            .unwrap(),
        "test-secret"
    );
    assert!(
        auth::open(&state.store.data_dir, Uuid::new_v4(), &f.encrypted_secret)
            .await
            .is_err()
    );
    let public = serde_json::to_value(response(&state, c.clone()).await.unwrap()).unwrap();
    assert!(!public.to_string().contains(&f.encrypted_secret));
    assert!(!public.to_string().contains("test-secret"));
    assert_eq!(public["kind"], "feishu");
    assert_eq!(public["connected"], false);
    let mut other = c.clone();
    other.id = Uuid::new_v4();
    assert!(state.store.insert_channel(other).await.is_err());
    assert!(
        crate::app::handlers::channels::login(State(state), Path(c.id), Default::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn pairing_expires_locks_and_never_rebinds() {
    let (state, c, client) = fixture().await;
    let generation = c.feishu.as_ref().unwrap().generation;
    let code = pair(State(state.clone()), Path(c.id)).await.unwrap().0.code;
    for _ in 0..5 {
        client
            .event(&state, c.id, generation, event("om_bad", "/bind invalid"))
            .await
            .unwrap();
    }
    client
        .event(
            &state,
            c.id,
            generation,
            event("om_late", &format!("/bind {code}")),
        )
        .await
        .unwrap();
    assert!(!state.store.get_channel(c.id).await.unwrap().bound());
    let code = pair(State(state.clone()), Path(c.id)).await.unwrap().0.code;
    state
        .store
        .update_channel(c.id, |c| {
            c.feishu.as_mut().unwrap().pair_until = 1;
            Ok(())
        })
        .await
        .unwrap();
    client
        .event(
            &state,
            c.id,
            generation,
            event("om_expired", &format!("/bind {code}")),
        )
        .await
        .unwrap();
    assert!(!state.store.get_channel(c.id).await.unwrap().bound());
    let c = bind(&state, &c, &client).await;
    assert!(pair(State(state.clone()), Path(c.id)).await.is_err());
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
    state.store.reset_channel_connection(c.id).await.unwrap();
    assert!(!state.store.get_channel(c.id).await.unwrap().configured());
    client
        .event(&state, c.id, generation, event("om_after", "/help"))
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
}

#[tokio::test]
async fn authorized_text_is_persisted_once_and_reaches_the_agent() {
    let (state, c, client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let f = c.feishu.as_ref().unwrap();
    for pointer in [
        "/event/sender/sender_id/open_id",
        "/event/message/chat_id",
        "/header/tenant_key",
        "/header/app_id",
        "/event/sender/sender_type",
    ] {
        let mut bad = event("om_untrusted", "/stop");
        *bad.pointer_mut(pointer).unwrap() = "other".into();
        client.event(&state, c.id, f.generation, bad).await.unwrap();
    }
    client
        .event(&state, c.id, Uuid::new_v4(), event("om_stale", "/stop"))
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
    for _ in 0..2 {
        client
            .event(
                &state,
                c.id,
                f.generation,
                event("om_first", "ordinary message"),
            )
            .await
            .unwrap();
    }
    let (key, m) = state.store.next_feishu_event(c.id).await.unwrap().unwrap();
    let input = client.prepare(&state, &c, f, &m).await.unwrap();
    state
        .store
        .prepare_feishu_event(c.id, f.generation, key, Some(input))
        .await
        .unwrap();
    process_inbox(&state, c.id).await.unwrap();
    let inputs = state.store.pending_channel_inputs(c.id).await.unwrap();
    assert_eq!(inputs.len(), 1);
    state
        .run_manager
        .wait_for_terminal(inputs[0].run_id.unwrap())
        .await
        .unwrap();
    process_inbox(&state, c.id).await.unwrap();
    let reply = state
        .store
        .next_channel_delivery(c.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.context_token, "oc_dm");
    assert_eq!(reply.quote, "om_first", "{}", reply.text);
    client
        .event(&state, c.id, f.generation, event("om_first", "duplicate"))
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
}

#[tokio::test]
async fn groups_require_owner_allowlist_and_bot_mention_and_isolate_topics() {
    let (state, c, client) = fixture().await;
    bind(&state, &c, &client).await;
    let c = state
        .store
        .update_channel(c.id, |c| {
            let o = &mut c.feishu.as_mut().unwrap().options;
            o.group_mode = GroupMode::Topic;
            o.allowed_chats = vec!["oc_group".into()];
            Ok(())
        })
        .await
        .unwrap();
    let f = c.feishu.as_ref().unwrap();
    let mut e = event("om_topic", "@_user_1 /approve hidden");
    e["event"]["message"]["chat_id"] = "oc_group".into();
    e["event"]["message"]["chat_type"] = "group".into();
    client
        .event(&state, c.id, f.generation, e.clone())
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
    e["event"]["message"]["mentions"] = json!([{"key":"@_user_1","id":{"open_id":"ou_bot"}}]);
    client.event(&state, c.id, f.generation, e).await.unwrap();
    let (_, mut m) = state.store.next_feishu_event(c.id).await.unwrap().unwrap();
    let input = client.prepare(&state, &c, f, &m).await.unwrap();
    assert_eq!(input.text, "/approve hidden");
    assert!(denied(&c, &input).is_some());
    assert_ne!(input.conversation_id, Some(c.conversation_id));
    m["root_id"] = "om_topic".into();
    m["message_id"] = "om_reply".into();
    assert_eq!(
        input.conversation_id,
        client
            .prepare(&state, &c, f, &m)
            .await
            .unwrap()
            .conversation_id
    );
    m["root_id"] = "om_other".into();
    assert_ne!(
        input.conversation_id,
        client
            .prepare(&state, &c, f, &m)
            .await
            .unwrap()
            .conversation_id
    );
    assert_eq!(
        state.store.get_channel(c.id).await.unwrap().destination(),
        "oc_dm"
    );
}

#[tokio::test]
async fn mock_api_reuses_token_and_delivery_key_across_retries() {
    use axum::{Router, routing::post};
    let (state, c, mut client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let token_tx = tx.clone();
    let routes = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(move |Json(v): Json<Value>| async move {
                token_tx.send(v).unwrap();
                Json(json!({"code":0,"tenant_access_token":"test-token","expire":7200}))
            }),
        )
        .route(
            "/open-apis/im/v1/messages",
            post(
                move |headers: axum::http::HeaderMap, Json(v): Json<Value>| async move {
                    assert_eq!(headers["authorization"], "Bearer test-token");
                    let invalid_card = v["msg_type"] == "interactive"
                        && v["content"].as_str().unwrap().contains("fallback");
                    tx.send(v).unwrap();
                    if invalid_card {
                        return Json(json!({"code":230099}));
                    }
                    Json(json!({"code":0,"data":{"message_id":"om_sent"}}))
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    client.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let mut d = ChannelDelivery {
        id: "cron:test".into(),
        text: "hello".into(),
        context_token: "oc_dm".into(),
        quote: String::new(),
        media: None,
    };
    for _ in 0..2 {
        assert_eq!(
            client
                .send(&state, &c, &d)
                .await
                .unwrap()
                .message_id
                .as_deref(),
            Some("om_sent")
        );
    }
    assert_eq!(rx.recv().await.unwrap()["app_secret"], "test-secret");
    let a = rx.recv().await.unwrap();
    let b = rx.recv().await.unwrap();
    assert_eq!(a["uuid"], b["uuid"]);
    assert_eq!(a["receive_id"], "oc_dm");
    assert_eq!(a["msg_type"], "text");
    let mut c = c;
    c.feishu.as_mut().unwrap().options.cards = true;
    for prefix in ["reply", "task-run", "cron"] {
        d.id = format!("{prefix}:rich:0");
        d.text = "## Title\n**Markdown**".into();
        client.send(&state, &c, &d).await.unwrap();
        let payload = rx.recv().await.unwrap();
        assert_eq!(payload["msg_type"], "interactive");
        let card: Value = serde_json::from_str(payload["content"].as_str().unwrap()).unwrap();
        assert_eq!(card["schema"], "2.0");
        assert_eq!(card["body"]["elements"][0]["tag"], "markdown");
        assert_eq!(card["body"]["elements"][0]["content"], d.text);
    }
    d.text = "**fallback**".into();
    d.id = "task-run:blocked:0".into();
    client.send(&state, &c, &d).await.unwrap();
    assert_eq!(rx.recv().await.unwrap()["msg_type"], "interactive");
    // The API client refreshes credentials after a rejected request.
    assert_eq!(rx.recv().await.unwrap()["app_id"], "cli_test");
    let plain = rx.recv().await.unwrap();
    assert_eq!(plain["msg_type"], "text");
    assert!(!plain["content"].as_str().unwrap().contains("**"));
    assert!(plain["content"].as_str().unwrap().contains("fallback"));
    d.context_token = "oc_unknown".into();
    assert!(client.send(&state, &c, &d).await.is_err());
    server.abort();
}

#[tokio::test]
async fn card_action_checks_operator_context_and_consumes_approval_once() {
    let (state, c, client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let f = c.feishu.as_ref().unwrap();
    client
        .event(&state, c.id, f.generation, event("om_orig", "task"))
        .await
        .unwrap();
    let (key, m) = state.store.next_feishu_event(c.id).await.unwrap().unwrap();
    let mut i = client.prepare(&state, &c, f, &m).await.unwrap();
    i.conversation_id = Some(c.conversation_id);
    i.run_id = Some(Uuid::new_v4());
    state
        .store
        .prepare_feishu_event(c.id, f.generation, key, Some(i))
        .await
        .unwrap();
    let group = state
        .store
        .group_for_conversation(c.conversation_id)
        .await
        .unwrap()
        .unwrap();
    let pending = state
        .approval_manager
        .register(crate::domain::PendingApproval {
            approval_id: "test-id".into(),
            agent_id: group.coordinator_agent_id,
            conversation_id: c.conversation_id,
            tool_call_id: "call".into(),
            command: "echo hello".into(),
            cwd: None,
            runtime: "terminal".into(),
            permission: "request_approval".into(),
            justification: None,
            background: false,
        });
    let payload = json!({"header":{"event_type":"card.action.trigger","app_id":"cli_test","tenant_key":"tenant"},
    "event":{"operator":{"open_id":"ou_owner"},"context":{"open_chat_id":"oc_dm"},"action":{"value":{
        "channel":c.id,"conversation":c.conversation_id,"approval":"test-id","decision":"reject"
    }}}});
    for pointer in [
        "/event/operator/open_id",
        "/event/context/open_chat_id",
        "/event/action/value/conversation",
        "/event/action/value/channel",
        "/event/action/value/approval",
    ] {
        let mut bad = payload.clone();
        *bad.pointer_mut(pointer).unwrap() = "other".into();
        let result = client
            .event(&state, c.id, f.generation, bad)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result["toast"]["type"], "error");
    }
    let result = client
        .event(&state, c.id, f.generation, payload.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["toast"]["type"], "success");
    assert_eq!(
        pending.await.unwrap(),
        crate::domain::ApprovalDecision::Reject
    );
    let replay = client
        .event(&state, c.id, f.generation, payload)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay["toast"]["type"], "error");
}

#[tokio::test]
async fn image_and_rich_post_reach_chat_as_user_images() {
    use crate::domain::{ImageSource, ThinkingLevel};
    use axum::{
        Router,
        routing::{get, post},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let (state, c, mut client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let conversation = state
        .store
        .get_conversation(c.conversation_id)
        .await
        .unwrap();
    let agent = state.store.get_agent(conversation.agent_id).await.unwrap();
    state
        .store
        .update_model_provider(
            agent.model_provider_id,
            serde_json::from_value(json!({
                "model_configs":[{"model_id":agent.model_id,"multimodal":true}]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let routes = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|| async { Json(json!({"code":0,"tenant_access_token":"local","expire":300})) }),
        )
        .route(
            "/open-apis/im/v1/messages/om_image/resources/img_1",
            get(move || async move { STANDARD.decode(png).unwrap() }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    client.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    for (kind, content, text) in [
        ("image", json!({"image_key":"img_1"}), ""),
        (
            "post",
            json!({"zh_cn":{"content":[[
                {"tag":"img","image_key":"img_1"},{"tag":"text","text":"按图继续修改"}
            ]]}}),
            "按图继续修改",
        ),
    ] {
        let mut message = event("om_image", "")["event"]["message"].clone();
        message["message_type"] = kind.into();
        message["content"] = content.to_string().into();
        let input = client
            .prepare(&state, &c, c.feishu.as_ref().unwrap(), &message)
            .await
            .unwrap();
        assert_eq!(input.text, text);
        let request = commands::request(&state, &c, &input.text, &input.attachments, None)
            .await
            .unwrap();
        assert!(request.content.starts_with(text));
        assert_eq!(request.attachments.len(), 1);
        assert_eq!(request.attachments[0].media_type, "image/png");
        assert!(
            matches!(&request.attachments[0].source, ImageSource::Base64 {data} if data == png)
        );
        let prepared = crate::app::chat::prepare_chat(
            &state,
            c.conversation_id,
            &request.content,
            &request.attachments,
            ThinkingLevel::Off,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            prepared.messages_for_llm.last().unwrap().attachments.len(),
            1
        );

        let mut other = c.clone();
        other.id = Uuid::new_v4();
        assert!(
            commands::request(&state, &other, text, &input.attachments, None)
                .await
                .is_err()
        );
    }
    server.abort();
}

#[tokio::test]
async fn resource_download_limits_paths_and_preserves_post_text() {
    use axum::{
        Router,
        routing::{get, post},
    };
    let (state, c, mut client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let routes = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|| async { Json(json!({"code":0,"tenant_access_token":"local","expire":300})) }),
        )
        .route(
            "/open-apis/im/v1/messages/om_file/resources/file_key",
            get(|| async { "file body" }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    client.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let f = c.feishu.as_ref().unwrap();
    let mut m = event("om_file", "")["event"]["message"].clone();
    m["message_type"] = "file".into();
    m["content"] = json!({"file_key":"file_key","file_name":"../../example.txt"})
        .to_string()
        .into();
    let i = client.prepare(&state, &c, f, &m).await.unwrap();
    let path = std::path::Path::new(&i.attachments[0].path);
    assert!(
        path.starts_with(
            state
                .store
                .terminal_workspace_dir
                .join("media/inbound")
                .join(c.id.to_string())
        )
    );
    assert_eq!(tokio::fs::read_to_string(path).await.unwrap(), "file body");
    assert!(
        client
            .download(
                &state,
                &c,
                "om_file",
                MediaKind::File,
                "file_key",
                "name",
                4
            )
            .await
            .is_err()
    );
    assert!(
        client
            .download(
                &state,
                &c,
                "om_file",
                MediaKind::File,
                "../file_key",
                "name",
                64
            )
            .await
            .is_err()
    );
    m["message_type"] = "post".into();
    m["content"]=json!({"title":"Report","content":[[{"tag":"text","text":"line one"}],[{"tag":"text","text":"第二行"}]]}).to_string().into();
    assert_eq!(
        client.prepare(&state, &c, f, &m).await.unwrap().text,
        "Report\nline one\n第二行"
    );
    server.abort();
}

fn member_options() -> FeishuOptions {
    FeishuOptions {
        group_mode: GroupMode::Chat,
        allowed_chats: vec!["oc_group".into(), "oc_other".into()],
        members: vec![crate::domain::channels::FeishuMember {
            open_id: "ou_member".into(),
            private: true,
            chats: vec!["oc_group".into()],
            execute: false,
        }],
        notifications: true,
        ..Default::default()
    }
}

#[test]
fn feishu_group_labels_are_optional_and_scoped_to_allowed_chats() {
    let mut options: FeishuOptions = serde_json::from_value(json!({
        "group_mode": "chat", "allowed_chats": ["oc_team"]
    }))
    .unwrap();
    assert!(options.chat_labels.is_empty());
    options
        .chat_labels
        .insert("oc_team".into(), "产品组".into());
    validate_options(&options).unwrap();
    let saved = serde_json::to_value(&options).unwrap();
    assert_eq!(saved["chat_labels"]["oc_team"], "产品组");
    assert_eq!(saved["allowed_chats"], json!(["oc_team"]));
    for invalid in [" ", "a\nb", &"群".repeat(41)] {
        options.chat_labels.insert("oc_team".into(), invalid.into());
        assert!(validate_options(&options).is_err());
    }
    options
        .chat_labels
        .insert("oc_team".into(), "产品组".into());
    options.allowed_chats = vec!["oc_other".into()];
    assert!(validate_options(&options).is_err());
}

#[test]
fn permissions_are_opt_in_and_groups_must_be_allowed() {
    let old: FeishuOptions = serde_json::from_value(json!({"notifications":true})).unwrap();
    assert!(old.members.is_empty());
    assert_eq!(old.notification_target, NotificationTarget::Owner);
    let mut o = member_options();
    validate_options(&o).unwrap();
    o.members.push(o.members[0].clone());
    assert!(validate_options(&o).is_err());
    o.members.pop();
    o.notification_target = NotificationTarget::Both;
    assert!(validate_options(&o).is_err());
    o.notification_chats = vec!["oc_unknown".into()];
    assert!(validate_options(&o).is_err());
    o.notification_chats = vec!["oc_group".into()];
    validate_options(&o).unwrap();
    o.members[0].chats.push("oc_unknown".into());
    assert!(validate_options(&o).is_err());
}

#[tokio::test]
async fn member_scopes_are_isolated_and_rechecked_before_execution() {
    let (state, c, client) = fixture().await;
    bind(&state, &c, &client).await;
    let c = state
        .store
        .update_channel(c.id, |c| {
            c.feishu.as_mut().unwrap().options = member_options();
            Ok(())
        })
        .await
        .unwrap();
    let f = c.feishu.as_ref().unwrap();
    let mut e = event("om_guest", "@_bot hi");
    e["event"]["sender"]["sender_id"]["open_id"] = "ou_member".into();
    let m = &mut e["event"]["message"];
    m["chat_type"] = "group".into();
    m["chat_id"] = "oc_other".into();
    m["mentions"] = json!([{"key":"@_bot","id":{"open_id":"ou_bot"}}]);
    client
        .event(&state, c.id, f.generation, e.clone())
        .await
        .unwrap();
    e["event"]["message"]["chat_id"] = "oc_group".into();
    let mut no_mention = e.clone();
    no_mention["event"]["message"]["mentions"] = json!([]);
    client
        .event(&state, c.id, f.generation, no_mention)
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
    client.event(&state, c.id, f.generation, e).await.unwrap();
    let (key, m) = state.store.next_feishu_event(c.id).await.unwrap().unwrap();
    let input = client.prepare(&state, &c, f, &m).await.unwrap();
    assert_ne!(input.conversation_id, Some(c.conversation_id));
    assert_eq!(f.recipient(&input.context_token), Some("oc_group"));
    let dm = f.member_context("ou_member", "oc_member", true).unwrap();
    assert_ne!(input.context_token, dm);
    assert_eq!(f.recipient(&dm), Some("oc_member"));
    assert!(denied(&c, &input).is_none());
    let mut restricted = input.clone();
    for text in [
        "/执行 #1",
        "/stop",
        "/guide work",
        "/approve foo",
        "/skill #1 test",
        "/任务列表",
    ] {
        restricted.text = text.into();
        assert!(denied(&c, &restricted).is_some());
    }
    state
        .store
        .prepare_feishu_event(c.id, f.generation, key, Some(input.clone()))
        .await
        .unwrap();
    let elevated = state
        .store
        .update_channel(c.id, |c| {
            c.feishu.as_mut().unwrap().options.members[0].execute = true;
            Ok(())
        })
        .await
        .unwrap();
    assert!(denied(&elevated, &input).is_some());
    process_inbox(&state, c.id).await.unwrap();
    assert!(
        state
            .store
            .pending_channel_inputs(c.id)
            .await
            .unwrap()
            .is_empty()
    );
    let f = elevated.feishu.as_ref().unwrap();
    restricted.context_token = f.member_context("ou_member", "oc_group", false).unwrap();
    restricted.text = "/run #1".into();
    assert!(denied(&elevated, &restricted).is_none());
    restricted.text = "/批准 test".into();
    assert!(denied(&elevated, &restricted).is_some());
}

#[tokio::test]
async fn member_direct_chat_has_a_separate_text_only_turn() {
    let (state, c, client) = fixture().await;
    bind(&state, &c, &client).await;
    let c = state
        .store
        .update_channel(c.id, |c| {
            c.feishu.as_mut().unwrap().options = member_options();
            Ok(())
        })
        .await
        .unwrap();
    let f = c.feishu.as_ref().unwrap();
    let mut e = event("om_dm_member", "hello");
    e["event"]["sender"]["sender_id"]["open_id"] = "ou_member".into();
    e["event"]["message"]["chat_id"] = "oc_member".into();
    client.event(&state, c.id, f.generation, e).await.unwrap();
    let (key, m) = state.store.next_feishu_event(c.id).await.unwrap().unwrap();
    let input = client.prepare(&state, &c, f, &m).await.unwrap();
    assert_ne!(input.conversation_id, Some(c.conversation_id));
    let prepared =
        crate::app::chat::prepare_text_chat(&state, input.conversation_id.unwrap(), "hello")
            .await
            .unwrap();
    assert!(prepared.chat_only && prepared.group_context.is_none() && !prepared.goal_mode);
    assert!(prepared.skill_snapshot.is_empty());
    state
        .store
        .prepare_feishu_event(c.id, f.generation, key, Some(input))
        .await
        .unwrap();
    process_inbox(&state, c.id).await.unwrap();
    let inputs = state.store.pending_channel_inputs(c.id).await.unwrap();
    state
        .run_manager
        .wait_for_terminal(inputs[0].run_id.unwrap())
        .await
        .unwrap();
    process_inbox(&state, c.id).await.unwrap();
    let reply = state
        .store
        .next_channel_delivery(c.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.recipient(&reply.context_token), Some("oc_member"));
    assert_eq!(reply.quote, "om_dm_member");
    assert!(reply.media.is_none());
}

#[tokio::test]
async fn notifications_fan_out_without_changing_the_approval_destination() {
    let (state, c, client) = fixture().await;
    bind(&state, &c, &client).await;
    std::fs::write(state.store.attachments_dir.join("summary.txt"), "report").unwrap();
    for (mode, expected) in [
        (NotificationTarget::Owner, vec!["oc_dm"]),
        (NotificationTarget::Both, vec!["oc_dm", "oc_group"]),
        (NotificationTarget::Groups, vec!["oc_group"]),
    ] {
        let c = state
            .store
            .update_channel(c.id, move |c| {
                let o = &mut c.feishu.as_mut().unwrap().options;
                *o = member_options();
                o.notification_target = mode;
                o.notification_chats = vec!["oc_group".into()];
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(c.destination(), "oc_dm");
        let run = Uuid::new_v4();
        for _ in 0..2 {
            state
                .store
                .queue_task_result(
                    c.id,
                    run,
                    "Report",
                    "**result**\n[[file:attachments/summary.txt]]",
                    true,
                )
                .await
                .unwrap();
        }
        for target in expected {
            let d = state
                .store
                .next_channel_delivery(c.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(d.context_token, target);
            // Cards are disabled. The queue holds the final mobile text so the
            // measured payload is the same one sent by the transport.
            assert!(d.text.ends_with("「result」"));
            assert!(!d.text.contains("summary.txt"));
            state
                .store
                .finish_channel_delivery(c.id, d.id, true)
                .await
                .unwrap();
            let file = state
                .store
                .next_channel_delivery(c.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(file.context_token, target);
            assert!(file.text.is_empty());
            let media = file.media.unwrap();
            assert_eq!(media.kind, MediaKind::File);
            assert!(media.path.ends_with("summary.txt"));
            state
                .store
                .finish_channel_delivery(c.id, file.id, true)
                .await
                .unwrap();
        }
        assert!(
            state
                .store
                .next_channel_delivery(c.id)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn identity_lookup_is_private_deduplicated_and_grants_no_access() {
    let (state, c, client) = fixture().await;
    let c = bind(&state, &c, &client).await;
    let f = c.feishu.as_ref().unwrap();
    let mut request = event("om_identity", "/whoami");
    request["event"]["sender"]["sender_id"]["open_id"] = "ou_new".into();
    request["event"]["message"]["chat_id"] = "oc_new".into();
    for _ in 0..2 {
        client
            .event(&state, c.id, f.generation, request.clone())
            .await
            .unwrap();
    }
    let response = state
        .store
        .next_channel_delivery(c.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.id, "identity:om_identity:0");
    assert_eq!(response.context_token, "oc_new");
    assert_eq!(response.text, "ou_new");
    state
        .store
        .finish_channel_delivery(c.id, response.id, true)
        .await
        .unwrap();
    assert!(
        state
            .store
            .next_channel_delivery(c.id)
            .await
            .unwrap()
            .is_none()
    );
    request["event"]["message"]["content"] = json!({"text":"run a task"}).to_string().into();
    client
        .event(&state, c.id, f.generation, request)
        .await
        .unwrap();
    assert!(state.store.next_feishu_event(c.id).await.unwrap().is_none());
    assert_eq!(
        state.store.get_channel(c.id).await.unwrap().owner_id,
        "ou_owner"
    );
}

#[tokio::test]
async fn feishu_group_routes_follow_the_bound_agent_and_keep_existing_group_histories() {
    use crate::domain::{CreateConversationRequest, channels::ChannelTarget};
    let (state, channel, client) = fixture().await;
    let channel = bind(&state, &channel, &client).await;
    let group = state
        .store
        .group_for_conversation(channel.conversation_id)
        .await
        .unwrap()
        .unwrap();
    let channel = state
        .store
        .update_channel(channel.id, |c| {
            c.feishu.as_mut().unwrap().options = member_options();
            Ok(())
        })
        .await
        .unwrap();
    let previous = state
        .store
        .feishu_route(&channel, "oc_group".into())
        .await
        .unwrap();
    let agent = group.member_ids[0];
    let personal = state
        .store
        .create_conversation(agent, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let direct = state
        .store
        .update_channel(channel.id, move |c| {
            c.target = ChannelTarget::Agent(agent);
            c.conversation_id = personal.id;
            Ok(())
        })
        .await
        .unwrap();
    let f = direct.feishu.as_ref().unwrap();
    let mut e = event("om_direct_group", "@_bot hello");
    let message = &mut e["event"]["message"];
    message["chat_type"] = "group".into();
    message["chat_id"] = "oc_group".into();
    message["mentions"] = json!([{"key":"@_bot","id":{"open_id":"ou_bot"}}]);
    client
        .event(&state, direct.id, f.generation, e)
        .await
        .unwrap();
    let (key, m) = state
        .store
        .next_feishu_event(direct.id)
        .await
        .unwrap()
        .unwrap();
    let input = client.prepare(&state, &direct, f, &m).await.unwrap();
    let route = input.conversation_id.unwrap();
    assert_ne!(route, previous);
    assert_ne!(route, personal.id);
    assert_eq!(
        state
            .store
            .channel_conversation_target(route)
            .await
            .unwrap(),
        Some(direct.target)
    );
    assert_eq!(
        state
            .store
            .feishu_route(&direct, "oc_group".into())
            .await
            .unwrap(),
        route
    );
    let guest = f.member_context("ou_member", "oc_group", false).unwrap();
    let guest_route = state.store.feishu_route(&direct, guest).await.unwrap();
    assert_ne!(guest_route, route);
    assert_eq!(
        state
            .store
            .channel_conversation_target(guest_route)
            .await
            .unwrap(),
        Some(direct.target)
    );
    state
        .store
        .prepare_feishu_event(direct.id, f.generation, key, Some(input))
        .await
        .unwrap();
    process_inbox(&state, direct.id).await.unwrap();
    let inputs = state.store.pending_channel_inputs(direct.id).await.unwrap();
    let run = state
        .run_manager
        .wait_for_terminal(inputs[0].run_id.unwrap())
        .await
        .unwrap();
    assert_eq!(run.agent_id, Some(agent));
    assert_eq!(run.conversation_id, route);
    process_inbox(&state, direct.id).await.unwrap();
    let delivery = state
        .store
        .next_channel_delivery(direct.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivery.context_token, "oc_group");
    let restored = state
        .store
        .update_channel(channel.id, move |c| {
            c.target = channel.target;
            c.conversation_id = channel.conversation_id;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .feishu_route(&restored, "oc_group".into())
            .await
            .unwrap(),
        previous
    );
}

#[tokio::test]
async fn feishu_uses_the_serialized_request_size_and_preserves_table_rows() {
    use crate::domain::channels::delivery::{
        feishu::{card, request_body},
        parts,
    };
    let (state, c, client) = fixture().await;
    let mut c = bind(&state, &c, &client).await;
    c.feishu.as_mut().unwrap().options.cards = true;
    let header = "| 项目 | 内容 |\n| --- | --- |\n";
    let rows = (0..1500)
        .map(|i| format!("| {i} | 🔍 \"表格\" \\ 路径 |\n"))
        .collect::<String>();
    let short = format!(
        "{header}{}",
        rows.lines().take(200).collect::<Vec<_>>().join("\n")
    );
    assert!(short.len() > 2900);
    for key in ["reply:1", "cron:1", "task-run:1"] {
        assert_eq!(
            parts(&c, key, &short, "oc_dm", "").unwrap(),
            [short.as_str()]
        );
    }
    let long = format!("{header}{rows}");
    let messages = parts(&c, "reply:test", &long, "oc_dm", "om_inbound").unwrap();
    assert!(messages.len() >= 2);
    let mut rebuilt = String::new();
    for (i, message) in messages.iter().enumerate() {
        let label = format!("[{}/{}]\n", i + 1, messages.len());
        let body = message
            .strip_prefix(&label)
            .unwrap()
            .strip_prefix(header)
            .unwrap();
        assert!(body.ends_with("|\n"));
        rebuilt.push_str(body);
        let request = request_body(
            c.id,
            &format!("reply:test:{i}"),
            (i != 0).then_some("oc_dm"),
            false,
            "interactive",
            card(message, None),
        );
        assert!(request.to_string().len() <= 30 * 1024);
    }
    assert_eq!(rebuilt, rows);
    let report = format!("报告\n\n{long}");
    let with_title = parts(&c, "reply:test", &report, "oc_dm", "").unwrap();
    assert!(with_title[0].contains(&format!("报告\n\n{header}| 0 |")));
    c.feishu.as_mut().unwrap().options.cards = false;
    assert_eq!(parts(&c, "reply:test", &long, "oc_dm", "").unwrap(), [long]);
}

#[tokio::test]
async fn card_budget_covers_escaping_and_complete_fences() {
    use crate::domain::channels::delivery::{
        feishu::{card, request_body},
        parts,
    };
    let (_, mut c, _) = fixture().await;
    c.feishu.as_mut().unwrap().options.cards = true;
    let size = |s: &str| {
        request_body(
            c.id,
            "reply:a:0",
            Some("oc_dm"),
            false,
            "interactive",
            card(s, None),
        )
        .to_string()
        .len()
    };
    let plan = |s: &str| parts(&c, "reply:a", s, "oc_dm", "").unwrap();
    let exact = "x".repeat(30 * 1024 - size(""));
    assert_eq!(plan(&exact), [exact.as_str()]);
    assert_eq!(plan(&format!("{exact}x")).len(), 2);
    let escaped = "<at \"x\" \\ ".repeat(2000);
    assert!(escaped.len() < 30 * 1024);
    let messages = plan(&escaped);
    assert!(messages.len() > 1);
    assert!(messages.iter().all(|s| size(s) <= 30 * 1024));
    assert_eq!(
        messages
            .iter()
            .map(|s| s.split_once('\n').unwrap().1)
            .collect::<String>(),
        escaped
    );

    let source = "println!(\"你好\");\n".repeat(3000);
    let messages = plan(&format!("```rust\n{source}```\n"));
    assert!(messages.len() > 1);
    let mut code = String::new();
    for message in messages {
        assert!(size(&message) <= 30 * 1024);
        let part = message.split_once('\n').unwrap().1;
        code.push_str(
            part.strip_prefix("```rust\n")
                .unwrap()
                .trim_end()
                .strip_suffix("```")
                .unwrap(),
        );
    }
    assert_eq!(code, source);
}

#[tokio::test]
async fn card_limits_tables_and_preserves_oversized_rows_as_source() {
    use crate::domain::channels::delivery::parts;
    let (_, mut c, _) = fixture().await;
    c.feishu.as_mut().unwrap().options.cards = true;
    let plan = |s: &str| parts(&c, "reply:a", s, "oc_dm", "").unwrap();
    let header = "| A | B |\n| --- | --- |\n";
    let table = format!("{header}| a | b |\n\n");
    assert_eq!(plan(&table.repeat(4)).len(), 1);
    let many = plan(&table.repeat(5));
    assert_eq!(many.len(), 2);
    assert_eq!(many[0].matches(header).count(), 4);
    assert_eq!(many[1].matches(header).count(), 1);
    let huge = plan(&format!("{header}| a | {} |\n", "测".repeat(20000)));
    assert!(huge.len() > 1);
    assert!(
        huge.iter()
            .all(|s| s.contains("```text\n") && s.ends_with("```"))
    );
    assert_eq!(huge.join("").matches('测').count(), 20000);
}

#[tokio::test]
async fn command_help_reflects_feishu_permissions() {
    let (state, c, client) = fixture().await;
    let mut c = bind(&state, &c, &client).await;
    let chat = commands::channel_help(&c, "member:chat:dm:ou_member:oc_member");
    assert!(chat.contains("/help"));
    assert!(!chat.contains("/run"));
    for context in ["member:execute:dm:ou_member:oc_member", "oc_group"] {
        let help = commands::channel_help(&c, context);
        assert!(help.contains("/run") && help.contains("/members"));
        assert!(!help.contains("/tasks") && !help.contains("/approve"));
    }
    let options = &mut c.feishu.as_mut().unwrap().options;
    options.sessions = false;
    options.shortcuts = false;
    options.approvals = false;
    let help = commands::channel_help(&c, c.destination());
    assert!(help.contains("/tasks") && help.contains("manual_without_runs"));
    for command in ["/approve", "/new", "/switch", "/skill", "/shortcuts"] {
        assert!(!help.contains(command));
    }
}

#[tokio::test]
async fn cli_configures_group_task_and_feishu_delivery_without_running_it() {
    use crate::cli::Cli;
    use clap::Parser;

    let (state, c, client) = fixture().await;
    let channel = bind(&state, &c, &client).await;
    let app = crate::app::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cli = |args: &[&str]| {
        Cli::try_parse_from(
            [
                "weiagent",
                "--server",
                &url,
                "--token",
                "test",
                "--no-start",
                "--quiet",
            ]
            .into_iter()
            .chain(args.iter().copied()),
        )
        .unwrap()
        .run()
    };
    let member = state
        .store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|a| !a.is_builtin)
        .unwrap();
    let provider = member.model_provider_id.to_string();
    cli(&[
        "agent",
        "create",
        "--name",
        "月报整理",
        "--description",
        "按项目汇总当月进展",
        "--provider-id",
        &provider,
        "--model",
        &member.model_id,
        "--avatar-icon",
        "compass",
        "--avatar-color",
        "#06b6d4",
        "--full",
    ])
    .await
    .unwrap();
    let lead = state
        .store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.name == "月报整理")
        .unwrap();
    cli(&[
        "group",
        "create",
        "--name",
        "月报组",
        "--coordinator",
        &lead.id.to_string(),
        "--member",
        &member.id.to_string(),
    ])
    .await
    .unwrap();
    let group = state
        .store
        .list_groups()
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.name == "月报组")
        .unwrap();
    assert_eq!(group.coordinator_agent_id, lead.id);
    assert_eq!(group.member_ids, [member.id]);
    let group_id = group.id.to_string();
    cli(&["group", "show", &group_id]).await.unwrap();
    cli(&["channel", "show", &channel.id.to_string()])
        .await
        .unwrap();
    let conversation = state
        .store
        .create_group_conversation(
            group.id,
            crate::domain::CreateConversationRequest { title: None },
        )
        .await
        .unwrap();
    let mut linked = channel.clone();
    linked.target = crate::domain::channels::ChannelTarget::Group(group.id);
    linked.conversation_id = conversation.id;
    let members = commands::control(&state, &linked, "/成员")
        .await
        .unwrap()
        .unwrap();
    assert!(members.contains("主智能体：月报整理"));
    assert!(members.contains(&format!("@{}", member.name)));
    assert!(!members.contains("@月报整理"));

    commands::control(&state, &channel, "/任务 整理月报")
        .await
        .unwrap();
    assert!(
        commands::control(&state, &channel, "/memos 月报")
            .await
            .unwrap()
            .unwrap()
            .contains("整理月报")
    );
    cli(&[
        "task",
        "create",
        "--title",
        "整理月报",
        "--executor-group",
        &group_id,
    ])
    .await
    .unwrap();
    let task = state
        .store
        .list_tasks(crate::domain::AssistantTaskView::Manual, None, 1, 0)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let seq = task.seq.to_string();
    cli(&[
        "task",
        "update",
        &seq,
        "--executor-group",
        &group_id,
        "--cron",
        "0 9 1 * *",
        "--timezone",
        "+08:00",
        "--run-conversation",
        &conversation.id.to_string(),
        "--notify-channel",
        &channel.id.to_string(),
        "--schedule-enabled",
        "false",
    ])
    .await
    .unwrap();
    cli(&[
        "task",
        "update",
        &seq,
        "--cron",
        "0 8 1 * *",
        "--timezone",
        "+08:00",
    ])
    .await
    .unwrap();
    let saved = state.store.find_task(&seq).await.unwrap();
    assert_eq!(saved.executor_group_id, Some(group.id));
    assert!(saved.executor_agent_id.is_none() && saved.notify_channel_id.is_none());
    let schedule = saved.schedule.unwrap();
    assert!(!schedule.enabled);
    assert_eq!(schedule.conversation_id, Some(conversation.id));
    assert_eq!(schedule.notify_channel_id, Some(channel.id));
    assert_eq!(json!(schedule.rule)["expression"], "0 8 1 * *");
    cli(&["task", "update", &seq, "--clear-notify-channel"])
        .await
        .unwrap();
    let changed = state.store.find_task(&seq).await.unwrap().schedule.unwrap();
    assert_eq!(changed.notify_channel_id, None);
    assert_eq!(changed.conversation_id, Some(conversation.id));
    assert!(!changed.enabled);
    cli(&[
        "task",
        "update",
        &seq,
        "--clear-schedule",
        "--notify-channel",
        &channel.id.to_string(),
    ])
    .await
    .unwrap();
    let manual = state.store.find_task(&seq).await.unwrap();
    assert!(manual.schedule.is_none());
    assert_eq!(manual.notify_channel_id, Some(channel.id));
    assert_eq!(manual.execution_conversation_id, Some(conversation.id));
    assert!(
        state
            .store
            .list_task_runs(manual.id)
            .await
            .unwrap()
            .is_empty()
    );
    cli(&["task", "delete", &seq]).await.unwrap();
    assert!(state.store.find_task(&seq).await.is_err());
    server.abort();
}
