use super::*;
use crate::domain::channels::{ChannelDelivery, ChannelKind, SendResult};

/// Each worker owns its transport. No token cache or connection is shared across channels.
pub(super) enum Transport {
    Weixin(reqwest::Client),
    Feishu(feishu::Client),
}

impl Transport {
    pub fn new(kind: ChannelKind) -> AppResult<Self> {
        Ok(match kind {
            ChannelKind::Weixin => Self::Weixin(weixin::client()?),
            ChannelKind::Feishu => Self::Feishu(feishu::Client::new()?),
        })
    }

    pub async fn receive(&self, state: AppState, id: Uuid) {
        match self {
            Self::Weixin(client) => {
                tokio::join!(
                    weixin_login::poll_loop(state.clone(), id, client.clone()),
                    typing::run(state, id, client.clone())
                );
            }
            Self::Feishu(client) => client.run(state, id).await,
        }
    }

    pub async fn send(
        &self,
        state: &AppState,
        channel: &Channel,
        delivery: &ChannelDelivery,
    ) -> AppResult<SendResult> {
        match self {
            Self::Weixin(client) => weixin::send(client, channel, delivery).await,
            Self::Feishu(client) => client.send(state, channel, delivery).await,
        }
    }
}
