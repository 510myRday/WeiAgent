//! Best-effort presence runs independently of message polling and delivery.
use super::{AppState, weixin};
use crate::{
    domain::channels::Channel,
    error::{AppError, AppResult},
};
use async_trait::async_trait;
use std::time::{Duration, Instant};
use uuid::Uuid;

const REFRESH_INTERVAL: Duration = Duration::from_secs(4);
const RETRY_INTERVAL: Duration = Duration::from_secs(10);
const TICKET_LIFETIME: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

#[async_trait]
trait Transport {
    async fn ticket(&self, channel: &Channel) -> AppResult<Option<String>>;
    async fn send(&self, channel: &Channel, ticket: &str, typing: bool) -> AppResult<()>;
}

#[async_trait]
impl Transport for reqwest::Client {
    async fn ticket(&self, channel: &Channel) -> AppResult<Option<String>> {
        tokio::time::timeout(REQUEST_TIMEOUT, weixin::typing_ticket(self, channel))
            .await
            .map_err(|_| AppError::Process("WeChat typing config timed out".into()))?
    }

    async fn send(&self, channel: &Channel, ticket: &str, typing: bool) -> AppResult<()> {
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            weixin::send_typing(self, channel, ticket, typing),
        )
        .await
        .map_err(|_| AppError::Process("WeChat typing update timed out".into()))?
    }
}

struct Ticket {
    value: String,
    context: String,
    fetched_at: Instant,
}

#[derive(Default)]
struct Indicator {
    channel: Option<Channel>,
    ticket: Option<Ticket>,
    active: bool,
    desired: bool,
    next_attempt: Option<Instant>,
}

impl Indicator {
    async fn update(
        &mut self,
        transport: &impl Transport,
        channel: Option<&Channel>,
        desired: bool,
        now: Instant,
    ) -> AppResult<()> {
        let same_binding = self.channel.as_ref().zip(channel).is_some_and(|(a, b)| {
            a.token == b.token
                && a.owner_id == b.owner_id
                && a.bot_id == b.bot_id
                && a.base_url == b.base_url
        });
        if !same_binding {
            if self.active
                && let (Some(previous), Some(ticket)) = (&self.channel, &self.ticket)
            {
                // A deleted, disabled or rebound channel must stop refreshing its old owner.
                let _ = transport.send(previous, &ticket.value, false).await;
            }
            *self = Self::default();
        }
        let Some(channel) = channel else {
            return Ok(());
        };
        self.channel = Some(channel.clone());
        if desired != self.desired {
            self.desired = desired;
            self.next_attempt = None;
        }
        if (!desired && !self.active) || self.next_attempt.is_some_and(|next| now < next) {
            return Ok(());
        }
        self.next_attempt = Some(now + RETRY_INTERVAL);
        if self.ticket.as_ref().is_none_or(|ticket| {
            ticket.context != channel.context_token
                || now.duration_since(ticket.fetched_at) >= TICKET_LIFETIME
        }) {
            let Some(value) = transport.ticket(channel).await? else {
                return Ok(());
            };
            self.ticket = Some(Ticket {
                value,
                context: channel.context_token.clone(),
                fetched_at: now,
            });
        }
        let ticket = &self.ticket.as_ref().unwrap().value;
        // Even an ambiguous timeout may have enabled presence on the server.
        self.active |= desired;
        if let Err(error) = transport.send(channel, ticket, desired).await {
            // Refresh rejected tickets, retaining the old one for best-effort disconnect cleanup.
            self.ticket.as_mut().unwrap().context.clear();
            return Err(error);
        }
        self.active = desired;
        self.next_attempt = Some(now + REFRESH_INTERVAL);
        Ok(())
    }
}

pub(in crate::app) async fn is_active(state: &AppState, id: Uuid) -> AppResult<bool> {
    let subscriptions = state.store.channel_subscription_ids(id).await?;
    let working = |conversation| {
        state
            .run_manager
            .active_for_conversation(conversation)
            .is_some_and(|run| {
                !run.status.is_terminal() && run.phase.as_deref() != Some("waiting_for_approval")
            })
    };
    if subscriptions.iter().any(|id| working(*id)) {
        return Ok(true);
    }
    // Delegated agents execute in child conversations after the coordinator returns.
    Ok(state
        .store
        .active_group_dispatches()
        .await?
        .iter()
        .any(|dispatch| {
            subscriptions.contains(&dispatch.conversation_id)
                && (matches!(dispatch.status.as_str(), "queued" | "replied")
                    || working(dispatch.child_conversation_id))
        }))
}

pub(super) async fn run(state: AppState, id: Uuid, client: reqwest::Client) {
    let mut indicator = Indicator::default();
    loop {
        let channel = match state.store.get_channel(id).await {
            Ok(channel) => Some(channel),
            Err(AppError::NotFound) => None,
            Err(error) => {
                tracing::warn!(channel_id=%id,%error,"could not read WeChat typing state");
                tokio::time::sleep(RETRY_INTERVAL).await;
                continue;
            }
        };
        let connected = channel.as_ref().filter(|c| {
            c.enabled
                && c.status != "expired"
                && c.status != "session_paused"
                && !c.token.is_empty()
                && !c.owner_id.is_empty()
                && !c.context_token.is_empty()
        });
        let desired = if connected.is_some() {
            match is_active(&state, id).await {
                Ok(active) => active,
                Err(error) => {
                    tracing::warn!(channel_id=%id,%error,"could not read WeChat task activity");
                    false
                }
            }
        } else {
            false
        };
        if let Err(error) = indicator
            .update(&client, connected, desired, Instant::now())
            .await
        {
            // Presence failures never delay replies or mark the channel disconnected.
            tracing::warn!(channel_id=%id,%error,"WeChat typing update failed");
        }
        if channel.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    #[derive(Default)]
    struct MockTransport {
        events: Mutex<Vec<String>>,
        fail_send: AtomicBool,
        missing_ticket: AtomicBool,
    }

    #[async_trait]
    impl Transport for MockTransport {
        async fn ticket(&self, channel: &Channel) -> AppResult<Option<String>> {
            self.events
                .lock()
                .unwrap()
                .push(format!("config:{}", channel.context_token));
            Ok((!self.missing_ticket.load(Ordering::Relaxed)).then(|| "ticket".into()))
        }

        async fn send(&self, channel: &Channel, ticket: &str, typing: bool) -> AppResult<()> {
            assert_eq!(ticket, "ticket");
            self.events
                .lock()
                .unwrap()
                .push(format!("{}:{typing}", channel.owner_id));
            if self.fail_send.swap(false, Ordering::Relaxed) {
                Err(AppError::Process("temporary failure".into()))
            } else {
                Ok(())
            }
        }
    }

    fn channel() -> Channel {
        serde_json::from_value(serde_json::json!({
            "id":Uuid::new_v4(),"name":"test","group_id":Uuid::new_v4(),
            "conversation_id":Uuid::new_v4(),"enabled":true,"status":"connected",
            "last_error":null,"created_at":chrono::Utc::now(),"updated_at":chrono::Utc::now(),
            "token":"token","owner_id":"owner","bot_id":"bot","context_token":"context"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn refreshes_long_runs_and_cancels_immediately_on_completion() {
        let transport = MockTransport::default();
        let channel = channel();
        let mut indicator = Indicator::default();
        let now = Instant::now();
        indicator
            .update(&transport, Some(&channel), false, now)
            .await
            .unwrap();
        assert!(transport.events.lock().unwrap().is_empty());
        indicator
            .update(&transport, Some(&channel), true, now)
            .await
            .unwrap();
        indicator
            .update(
                &transport,
                Some(&channel),
                true,
                now + Duration::from_secs(1),
            )
            .await
            .unwrap();
        indicator
            .update(&transport, Some(&channel), true, now + REFRESH_INTERVAL)
            .await
            .unwrap();
        indicator
            .update(
                &transport,
                Some(&channel),
                false,
                now + Duration::from_secs(5),
            )
            .await
            .unwrap();
        indicator
            .update(
                &transport,
                Some(&channel),
                false,
                now + Duration::from_secs(6),
            )
            .await
            .unwrap();
        assert_eq!(
            *transport.events.lock().unwrap(),
            ["config:context", "owner:true", "owner:true", "owner:false"]
        );
    }

    #[tokio::test]
    async fn refreshes_tickets_on_new_context_and_expiry() {
        let transport = MockTransport::default();
        let mut channel = channel();
        let mut indicator = Indicator::default();
        let now = Instant::now();
        indicator
            .update(&transport, Some(&channel), true, now)
            .await
            .unwrap();
        channel.context_token = "new-context".into();
        indicator
            .update(&transport, Some(&channel), true, now + REFRESH_INTERVAL)
            .await
            .unwrap();
        indicator
            .update(
                &transport,
                Some(&channel),
                true,
                now + TICKET_LIFETIME + REFRESH_INTERVAL,
            )
            .await
            .unwrap();
        assert_eq!(
            *transport.events.lock().unwrap(),
            [
                "config:context",
                "owner:true",
                "config:new-context",
                "owner:true",
                "config:new-context",
                "owner:true"
            ]
        );
    }

    #[tokio::test]
    async fn rebinding_and_disconnect_cancel_the_previous_owner() {
        let transport = MockTransport::default();
        let mut channel = channel();
        let mut indicator = Indicator::default();
        let now = Instant::now();
        indicator
            .update(&transport, Some(&channel), true, now)
            .await
            .unwrap();
        channel.owner_id = "new-owner".into();
        channel.token = "new-token".into();
        indicator
            .update(&transport, Some(&channel), true, now)
            .await
            .unwrap();
        indicator
            .update(&transport, None, false, now)
            .await
            .unwrap();
        assert_eq!(
            *transport.events.lock().unwrap(),
            [
                "config:context",
                "owner:true",
                "owner:false",
                "config:context",
                "new-owner:true",
                "new-owner:false"
            ]
        );
    }

    #[tokio::test]
    async fn failures_back_off_and_refresh_the_ticket_before_retrying() {
        let transport = MockTransport::default();
        transport.fail_send.store(true, Ordering::Relaxed);
        let channel = channel();
        let mut indicator = Indicator::default();
        let now = Instant::now();
        assert!(
            indicator
                .update(&transport, Some(&channel), true, now)
                .await
                .is_err()
        );
        indicator
            .update(&transport, Some(&channel), true, now + REFRESH_INTERVAL)
            .await
            .unwrap();
        assert_eq!(transport.events.lock().unwrap().len(), 2);
        indicator
            .update(&transport, Some(&channel), true, now + RETRY_INTERVAL)
            .await
            .unwrap();
        indicator
            .update(&transport, Some(&channel), false, now + RETRY_INTERVAL)
            .await
            .unwrap();
        assert_eq!(
            *transport.events.lock().unwrap(),
            [
                "config:context",
                "owner:true",
                "config:context",
                "owner:true",
                "owner:false"
            ]
        );
    }

    #[tokio::test]
    async fn missing_tickets_do_not_send_invalid_presence_or_poll_continuously() {
        let transport = MockTransport::default();
        transport.missing_ticket.store(true, Ordering::Relaxed);
        let channel = channel();
        let mut indicator = Indicator::default();
        let now = Instant::now();
        indicator
            .update(&transport, Some(&channel), true, now)
            .await
            .unwrap();
        indicator
            .update(&transport, Some(&channel), true, now + REFRESH_INTERVAL)
            .await
            .unwrap();
        indicator
            .update(&transport, Some(&channel), false, now + RETRY_INTERVAL)
            .await
            .unwrap();
        assert_eq!(*transport.events.lock().unwrap(), ["config:context"]);
    }
}
