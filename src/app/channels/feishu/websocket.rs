//! Feishu's protobuf WebSocket envelope (see larksuite/oapi-sdk-go/ws).
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use prost::Message as ProstMessage;
use std::{collections::HashMap, time::Instant};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Clone, ProstMessage)]
struct Header {
    #[prost(string, required, tag = "1")]
    key: String,
    #[prost(string, required, tag = "2")]
    value: String,
}

#[derive(Clone, ProstMessage)]
struct Frame {
    #[prost(uint64, required, tag = "1")]
    seq: u64,
    #[prost(uint64, required, tag = "2")]
    log: u64,
    #[prost(int32, required, tag = "3")]
    service: i32,
    #[prost(int32, required, tag = "4")]
    method: i32,
    #[prost(message, repeated, tag = "5")]
    headers: Vec<Header>,
    #[prost(string, tag = "6")]
    encoding: String,
    #[prost(string, tag = "7")]
    payload_type: String,
    #[prost(bytes, tag = "8")]
    payload: Vec<u8>,
    #[prost(string, tag = "9")]
    log_id: String,
}

impl Frame {
    fn header(&self, key: &str) -> &str {
        self.headers
            .iter()
            .find(|h| h.key == key)
            .map_or("", |h| &h.value)
    }
    fn ping(service: i32) -> Self {
        Self {
            service,
            headers: vec![Header {
                key: "type".into(),
                value: "ping".into(),
            }],
            ..Self::default()
        }
    }
    fn ack(&mut self, code: u16, elapsed: u128, data: Option<Value>) {
        self.headers.push(Header {
            key: "biz_rt".into(),
            value: elapsed.to_string(),
        });
        self.payload =
            json!({"code":code,"headers":null,"data":data.map(|v|STANDARD.encode(v.to_string()))})
                .to_string()
                .into_bytes();
    }
}

struct Parts {
    since: Instant,
    chunks: Vec<Option<Vec<u8>>>,
}
#[derive(Default)]
struct Fragments(HashMap<String, Parts>);

impl Fragments {
    fn complete(&mut self, frame: &mut Frame) -> AppResult<bool> {
        let sum = frame.header("sum").parse::<usize>().unwrap_or(1);
        let seq = frame.header("seq").parse::<usize>().unwrap_or(0);
        let key = frame.header("message_id").to_owned();
        if frame.payload.len() > 4 * 1024 * 1024 {
            return Err(closed());
        }
        if sum == 1 {
            return Ok(true);
        }
        self.0
            .retain(|_, v| v.since.elapsed() < Duration::from_secs(30));
        if sum > 256 || seq >= sum || key.is_empty() || self.0.len() > 64 {
            return Err(closed());
        }
        let parts = self.0.entry(key.clone()).or_insert_with(|| Parts {
            since: Instant::now(),
            chunks: vec![None; sum],
        });
        if parts.chunks.len() != sum {
            return Err(closed());
        }
        parts.chunks[seq] = Some(std::mem::take(&mut frame.payload));
        if parts.chunks.iter().flatten().map(Vec::len).sum::<usize>() > 4 * 1024 * 1024 {
            return Err(closed());
        }
        if parts.chunks.iter().any(Option::is_none) {
            return Ok(false);
        }
        frame.payload = self
            .0
            .remove(&key)
            .unwrap()
            .chunks
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        Ok(true)
    }
}

fn closed() -> AppError {
    AppError::Process("飞书长连接中断，正在重连".into())
}

async fn status(
    state: &AppState,
    id: Uuid,
    generation: Uuid,
    phase: &'static str,
    error: Option<String>,
) -> AppResult<()> {
    state
        .store
        .update_channel(id, move |c| {
            if c.enabled
                && c.feishu
                    .as_ref()
                    .is_some_and(|f| f.generation == generation)
            {
                c.status = match phase {
                    "online" if c.bound() => "connected",
                    "online" => "pending_binding",
                    other => other,
                }
                .into();
                c.last_error = error;
            }
            Ok(())
        })
        .await?;
    Ok(())
}

impl Client {
    pub(super) async fn listen(&self, state: &AppState, id: Uuid) {
        let mut failures = 0u32;
        loop {
            let Ok(c) = state.store.get_channel(id).await else {
                return;
            };
            let Some(f) = c.feishu.filter(|_| c.enabled) else {
                sleep(Duration::from_secs(1)).await;
                continue;
            };
            let generation = f.generation;
            let started = Instant::now();
            let initial = failures == 0;
            let session = async {
                if initial {
                    status(state, id, generation, "connecting", None).await?;
                }
                self.session(state, id, &f).await
            };
            tokio::pin!(session);
            let mut check = tokio::time::interval(Duration::from_secs(1));
            let error = loop {
                tokio::select! {
                    result=&mut session=>break result.err(),
                    _=check.tick()=>{
                        let Ok(current)=state.store.get_channel(id).await else{return};
                        if !current.enabled || current.feishu.is_none_or(|v|v.generation!=generation){break None}
                    }
                }
            };
            let Some(error) = error else {
                failures = 0;
                continue;
            };
            if started.elapsed().as_secs() > 60 {
                failures = 0
            }
            failures = (failures + 1).min(6);
            let _ = status(
                state,
                id,
                generation,
                "reconnecting",
                Some(error.to_string()),
            )
            .await;
            for _ in 0..(1 << failures) {
                sleep(Duration::from_secs(1)).await;
                let Ok(current) = state.store.get_channel(id).await else {
                    return;
                };
                if !current.enabled || current.feishu.is_none_or(|v| v.generation != generation) {
                    failures = 0;
                    break;
                }
            }
        }
    }

    pub(super) async fn session(
        &self,
        state: &AppState,
        id: Uuid,
        f: &FeishuConfig,
    ) -> AppResult<()> {
        let secret = auth::open(&state.store.data_dir, id, &f.encrypted_secret).await?;
        let response = self
            .http
            .post(format!("{}/callback/ws/endpoint", self.origin))
            .header("locale", "zh")
            .json(&json!({"AppID":f.app_id,"AppSecret":secret}))
            .send()
            .await
            .map_err(client::network)?
            .json::<Value>()
            .await
            .map_err(client::network)?;
        let code = response["code"].as_i64().unwrap_or(-1);
        if code != 0 {
            return Err(client::api_error(code));
        }
        let data = &response["data"];
        let url =
            reqwest::Url::parse(data["URL"].as_str().unwrap_or_default()).map_err(|_| closed())?;
        if url.scheme() != "wss"
            && !(cfg!(test) && url.scheme() == "ws" && url.host_str() == Some("127.0.0.1"))
        {
            return Err(closed());
        }
        let service = url
            .query_pairs()
            .find(|(k, _)| k == "service_id")
            .and_then(|(_, v)| v.parse().ok())
            .ok_or_else(closed)?;
        let (mut socket, _) = timeout(Duration::from_secs(12), connect_async(url.as_str()))
            .await
            .map_err(|_| closed())?
            .map_err(|_| closed())?;
        status(state, id, f.generation, "online", None).await?;
        let mut interval = data["ClientConfig"]["PingInterval"]
            .as_u64()
            .unwrap_or(120)
            .clamp(5, 300);
        let mut heartbeat = tokio::time::interval(Duration::from_secs(interval));
        let mut fragments = Fragments::default();
        let mut last = Instant::now();
        loop {
            let outgoing = tokio::select! {
                _=heartbeat.tick()=>{
                    if last.elapsed().as_secs()>interval*2+5{return Err(closed())}
                    Frame::ping(service)
                }
                item=socket.next()=>{
                    let data=match item {
                        Some(Ok(Message::Binary(bytes)))=>bytes,
                        Some(Ok(Message::Close(_)))|None|Some(Err(_))=>return Err(closed()),
                        _=>continue,
                    };
                    last=Instant::now();
                    let mut frame=Frame::decode(data).map_err(|_|closed())?;
                    if frame.method==0 {
                        if frame.header("type")=="pong" && let Ok(conf)=serde_json::from_slice::<Value>(&frame.payload) && let Some(next)=conf["PingInterval"].as_u64() && next!=interval && (5..=300).contains(&next) {
                            interval=next;
                            heartbeat=tokio::time::interval(Duration::from_secs(interval));
                        }
                        continue
                    }
                    if frame.method!=1 || !fragments.complete(&mut frame)?{continue}
                    let event=serde_json::from_slice(&frame.payload)?;
                    let result=timeout(Duration::from_millis(2400),self.event(state,id,f.generation,event)).await;
                    match result {
                        Ok(Ok(data))=>frame.ack(200,last.elapsed().as_millis(),data),
                        _=>frame.ack(500,last.elapsed().as_millis(),None),
                    }
                    frame
                }
            };
            timeout(
                Duration::from_secs(5),
                socket.send(Message::Binary(outgoing.encode_to_vec().into())),
            )
            .await
            .map_err(|_| closed())?
            .map_err(|_| closed())?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bind, event, fixture};
    use super::*;

    #[tokio::test]
    async fn real_websocket_handshake_ping_fragmented_event_and_ack_after_commit() {
        let (state, c, mut client) = fixture().await;
        let c = bind(&state, &c, &client).await;
        let gateway = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/events?service_id=77",
            gateway.local_addr().unwrap()
        );
        let http = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        client.origin = format!("http://{}", http.local_addr().unwrap());
        let api = axum::Router::new().route(
            "/callback/ws/endpoint",
            axum::routing::post(move |Json(data): Json<Value>| async move {
                assert_eq!(data["AppID"], "cli_test");
                assert_eq!(data["AppSecret"], "test-secret");
                Json(json!({"code":0,"data":{"URL":endpoint,"ClientConfig":{"PingInterval":60}}}))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(http, api).await.unwrap() });
        let app = state.clone();
        let id = c.id;
        let session =
            tokio::spawn(async move { client.session(&app, id, c.feishu.as_ref().unwrap()).await });
        timeout(Duration::from_secs(6), async {
            let mut ws = tokio_tungstenite::accept_async(gateway.accept().await.unwrap().0)
                .await
                .unwrap();
            let ping = Frame::decode(ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(ping.header("type"), "ping");
            assert_eq!(ping.service, 77);
            let data = event("om_network", "/help").to_string();
            let chunks = data.as_bytes().split_at(20);
            for (seq, payload) in [(1, chunks.1), (0, chunks.0)] {
                let headers = [
                    ("type", "event"),
                    ("message_id", "network"),
                    ("sum", "2"),
                    ("seq", &seq.to_string()),
                ]
                .into_iter()
                .map(|(k, v)| Header {
                    key: k.into(),
                    value: v.into(),
                })
                .collect();
                let frame = Frame {
                    method: 1,
                    service: 77,
                    headers,
                    payload: payload.to_vec(),
                    ..Frame::default()
                };
                ws.send(Message::Binary(frame.encode_to_vec().into()))
                    .await
                    .unwrap();
            }
            let ack = Frame::decode(ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&ack.payload).unwrap()["code"],
                200
            );
            assert_eq!(ack.header("message_id"), "network");
            assert_eq!(
                state.store.next_feishu_event(id).await.unwrap().unwrap().0,
                "om_network"
            );
        })
        .await
        .unwrap();
        session.abort();
        server.abort();
    }
}
