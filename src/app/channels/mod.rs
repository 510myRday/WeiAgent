pub(super) mod commands;
pub(crate) mod feishu;
mod inbox;
pub(crate) mod media;
mod outbox;
mod transport;
pub(super) mod typing;
pub(crate) mod weixin;
mod weixin_login;
pub(super) use inbox::*;
use transport::Transport;

use super::{AppState, handlers::conversations::start_message_run};
use crate::{
    domain::channels::{Channel, ChannelInput},
    error::{AppError, AppResult},
};
use chrono::Utc;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

const SESSION_PAUSE: chrono::Duration = chrono::Duration::hours(1);
/// `claimed` is only an atomic hand-off between queue reads and the next state
/// transition. If a worker dies or a request is cancelled in that gap, return
/// the row to pending instead of hiding it from the inbox worker forever.
const CHANNEL_CLAIM_LEASE_SECS: i64 = 30;

fn session_pause_remaining(channel: &Channel) -> Option<Duration> {
    channel
        .session_paused_until?
        .signed_duration_since(Utc::now())
        .to_std()
        .ok()
        .filter(|remaining| !remaining.is_zero())
}

fn next_session_pause() -> chrono::DateTime<Utc> {
    Utc::now() + SESSION_PAUSE
}

/// Best-effort lifecycle cleanup before the channel worker is aborted.
pub async fn notify_shutdown(state: &AppState) {
    let Ok(channels) = state.store.list_channels().await else {
        return;
    };
    let Ok(client) = weixin::client() else {
        return;
    };
    let stops = channels.into_iter().filter_map(|channel| {
        (channel.kind==crate::domain::channels::ChannelKind::Weixin && channel.enabled && !channel.token.is_empty() && !channel.base_url.is_empty()).then(|| {
            let client = client.clone();
            async move {
                if let Err(error) =
                    tokio::time::timeout(Duration::from_secs(5), weixin::notify_stop(&client, &channel))
                        .await
                        .map_err(|_| AppError::Process("notifyStop timed out".into()))
                        .and_then(|result| result)
                {
                    tracing::warn!(channel_id=%channel.id,%error,"WeChat notifyStop failed during shutdown");
                }
            }
        })
    });
    futures_util::future::join_all(stops).await;
}

pub fn start(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(error) = state.store.recover_channel_inputs().await {
            tracing::error!(%error,"could not recover channel inbox");
            return;
        }
        let mut workers = JoinSet::new();
        let mut active = HashSet::new();
        loop {
            match state.store.list_channels().await {
                Ok(channels) => {
                    for channel in channels {
                        if active.insert(channel.id) {
                            let state = state.clone();
                            workers.spawn(async move {
                                let id = channel.id;
                                run(state, id).await;
                                id
                            });
                        }
                    }
                }
                Err(error) => tracing::warn!(%error,"could not load channels"),
            }
            tokio::select! {
                Some(result)=workers.join_next(),if !workers.is_empty()=>{match result {Ok(id)=>{active.remove(&id);},Err(error)=>{tracing::error!(%error,"channel worker stopped");active.clear();workers.abort_all();while workers.join_next().await.is_some(){}}}},
                _=tokio::time::sleep(Duration::from_secs(1))=>{},
            }
        }
    })
}

async fn run(state: AppState, id: Uuid) {
    let Ok(c) = state.store.get_channel(id).await else {
        return;
    };
    let transport = match Transport::new(c.kind) {
        Ok(t) => t,
        Err(error) => {
            tracing::error!(%error,"channel initialization failed");
            return;
        }
    };
    tokio::join!(
        transport.receive(state.clone(), id),
        inbox::inbox_loop(state.clone(), id),
        outbox::outbox_loop(state.clone(), id, &transport)
    );
}
