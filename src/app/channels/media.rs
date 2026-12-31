//! iLink media transport: AES-128-ECB, CDN upload/download, and item payloads.
use crate::{
    app::channels::weixin,
    domain::channels::{Channel, ChannelMedia, MediaKind},
    error::{AppError, AppResult},
    http_client::{HttpClientConfig, build_reqwest_client},
};
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use md5::{Digest, Md5};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use uuid::Uuid;

const CDN_BASE_URL: &str = "https://novac2c.cdn.weixin.qq.com/c2c";
const MEDIA_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_INBOUND_BYTES: usize = 100 * 1024 * 1024;
const UPLOAD_ATTEMPTS: usize = 3;
const DOWNLOAD_ATTEMPTS: usize = 3;
const MAX_CDN_REDIRECTS: usize = 3;

fn media_client() -> AppResult<Client> {
    build_reqwest_client(
        HttpClientConfig::new()
            .connect_timeout(Duration::from_secs(10))
            .redirect_policy(media_redirect_policy()),
    )
    .map_err(AppError::Process)
}

fn media_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_CDN_REDIRECTS {
            attempt.error("too many WeChat CDN redirects")
        } else if trusted_redirect_url(attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("WeChat CDN redirected to an untrusted host")
        }
    })
}

fn trusted_redirect_url(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    url.scheme() == "https"
        && (host == "weixin.qq.com"
            || host.ends_with(".weixin.qq.com")
            || host == "qpic.cn"
            || host.ends_with(".qpic.cn"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none_or(|port| port == 443)
}

struct Uploaded {
    encrypt_query_param: String,
    aes_key: String,
    aeskey_hex: String,
    cipher_size: usize,
    plain_size: usize,
    md5: String,
}

#[derive(Clone)]
struct EncryptedMedia {
    encrypt_query_param: String,
    aes_key: Option<String>,
    full_url: Option<String>,
}

pub(super) fn encrypt(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let cipher = aes::Aes128::new(GenericArray::from_slice(key));
    let mut buffer = data.to_vec();
    let padding = 16 - data.len() % 16;
    buffer.extend(std::iter::repeat_n(padding as u8, padding));
    for block in buffer.chunks_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
    }
    buffer
}

pub(super) fn decrypt(data: &[u8], key: &[u8; 16]) -> AppResult<Vec<u8>> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err(AppError::Process("微信媒体密文长度无效".into()));
    }
    let cipher = aes::Aes128::new(GenericArray::from_slice(key));
    let mut buffer = data.to_vec();
    for block in buffer.chunks_mut(16) {
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
    }
    let padding = *buffer
        .last()
        .ok_or_else(|| AppError::Process("微信媒体解密失败".into()))? as usize;
    if !(1..=16).contains(&padding) || buffer.len() < padding {
        return Err(AppError::Process("微信媒体解密失败".into()));
    }
    if !buffer[buffer.len() - padding..]
        .iter()
        .all(|byte| *byte as usize == padding)
    {
        return Err(AppError::Process("微信媒体解密失败".into()));
    }
    buffer.truncate(buffer.len() - padding);
    Ok(buffer)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random_hex() -> String {
    hex(Uuid::new_v4().as_bytes())
}

/// The wire format expects base64 over the ascii hex key, not the raw bytes.
fn aes_key_base64(key: &[u8; 16]) -> String {
    STANDARD.encode(hex(key))
}

fn parse_aes_key(raw: &str) -> AppResult<[u8; 16]> {
    let trimmed = raw.trim();
    if trimmed.len() == 32 && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let decoded = hex_decode(trimmed)?;
        return decoded
            .try_into()
            .map_err(|_| AppError::Process("微信媒体密钥长度无效".into()));
    }
    let decoded = STANDARD
        .decode(trimmed)
        .map_err(|_| AppError::Process("微信媒体密钥格式无效".into()))?;
    if decoded.len() == 16 {
        return decoded
            .try_into()
            .map_err(|_| AppError::Process("微信媒体密钥长度无效".into()));
    }
    if decoded.len() == 32 && decoded.iter().all(|byte| byte.is_ascii_hexdigit()) {
        return hex_decode(&String::from_utf8_lossy(&decoded))?
            .try_into()
            .map_err(|_| AppError::Process("微信媒体密钥长度无效".into()));
    }
    Err(AppError::Process("微信媒体密钥长度无效".into()))
}

fn hex_decode(value: &str) -> AppResult<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return Err(AppError::Process("微信媒体密钥格式无效".into()));
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .map_err(|_| AppError::Process("微信媒体密钥格式无效".into()))
        })
        .collect()
}

struct VoicePayload {
    bytes: Vec<u8>,
    encode_type: u8,
    sample_rate: Option<u32>,
    playtime: Option<u64>,
}

pub(crate) async fn item(
    client: &Client,
    channel: &Channel,
    media: &ChannelMedia,
) -> AppResult<Value> {
    let metadata = tokio::fs::metadata(&media.path)
        .await
        .map_err(|_| AppError::BadRequest("附件无法读取，可能已被移动或删除".into()))?;
    if metadata.len() > crate::domain::channels::attachments::MAX_OUTBOUND_BYTES {
        return Err(AppError::BadRequest("附件超过 100MB 上限，未发送".into()));
    }
    let bytes = tokio::fs::read(&media.path)
        .await
        .map_err(|_| AppError::BadRequest("附件无法读取，可能已被移动或删除".into()))?;
    if bytes.len() as u64 > crate::domain::channels::attachments::MAX_OUTBOUND_BYTES {
        return Err(AppError::BadRequest("附件超过 100MB 上限，未发送".into()));
    }
    let voice = (media.kind == MediaKind::Voice)
        .then(|| prepare_voice(&media.path, &bytes))
        .transpose()?;
    let upload_bytes = voice
        .as_ref()
        .map(|voice| voice.bytes.as_slice())
        .unwrap_or(&bytes);
    let uploaded = upload(
        client,
        &channel.base_url,
        &channel.token,
        &channel.owner_id,
        upload_bytes,
        media.kind.media_type(),
    )
    .await?;
    let name = Path::new(&media.path)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    Ok(match media.kind {
        MediaKind::Image => json!({
            "type": 2,
            "image_item": {
                "media": media_ref(&uploaded),
                "aeskey": uploaded.aeskey_hex,
                "mid_size": uploaded.cipher_size,
            },
        }),
        MediaKind::Video => json!({
            "type": 5,
            "video_item": {
                "media": media_ref(&uploaded),
                "video_size": uploaded.cipher_size,
                "video_md5": uploaded.md5,
            },
        }),
        MediaKind::File => json!({
            "type": 4,
            "file_item": {
                "media": media_ref(&uploaded),
                "file_name": name,
                "len": uploaded.plain_size.to_string(),
                "md5": uploaded.md5,
            },
        }),
        MediaKind::Voice => {
            let voice = voice.expect("voice payload prepared above");
            let mut item = json!({
                "type": 3,
                "voice_item": {
                    "media": media_ref(&uploaded),
                    "encode_type": voice.encode_type,
                },
            });
            if let Some(playtime) = voice.playtime {
                item["voice_item"]["playtime"] = json!(playtime);
            }
            if let Some(sample_rate) = voice.sample_rate {
                item["voice_item"]["sample_rate"] = json!(sample_rate);
            }
            item
        }
    })
}

fn media_ref(uploaded: &Uploaded) -> Value {
    json!({
        "encrypt_query_param": uploaded.encrypt_query_param,
        "aes_key": uploaded.aes_key,
        "encrypt_type": 1,
    })
}

fn prepare_voice(path: &str, bytes: &[u8]) -> AppResult<VoicePayload> {
    let extension = Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "wav" | "wave" => {
            let (samples, sample_rate) = wav_pcm_mono_16(bytes).ok_or_else(|| {
                AppError::BadRequest("语音 WAV 需要是 16-bit PCM，可转换为单声道后重试".into())
            })?;
            let target_rate = 24_000u32;
            let samples = resample_mono(&samples, sample_rate, target_rate);
            let mut pcm = Vec::with_capacity(samples.len() * 2);
            for sample in &samples {
                pcm.extend_from_slice(&sample.to_le_bytes());
            }
            let encoded = silk_codec::encode_silk(&pcm, target_rate as i32, 24_000, true)
                .map_err(|_| AppError::Process("语音转换为 SILK 失败".into()))?;
            Ok(VoicePayload {
                bytes: encoded,
                encode_type: 6,
                sample_rate: Some(target_rate),
                playtime: Some(samples.len() as u64 * 1_000 / target_rate as u64),
            })
        }
        "pcm" => {
            let sample_rate = 24_000u32;
            let encoded = silk_codec::encode_silk(bytes, sample_rate as i32, 24_000, true)
                .map_err(|_| AppError::Process("PCM 语音转换为 SILK 失败".into()))?;
            Ok(VoicePayload {
                bytes: encoded,
                encode_type: 6,
                sample_rate: Some(sample_rate),
                playtime: Some(bytes.len() as u64 / 2 * 1_000 / sample_rate as u64),
            })
        }
        "silk" => Ok(VoicePayload {
            bytes: bytes.to_vec(),
            encode_type: 6,
            sample_rate: None,
            playtime: None,
        }),
        "amr" => Ok(VoicePayload {
            bytes: bytes.to_vec(),
            encode_type: 5,
            sample_rate: None,
            playtime: None,
        }),
        "mp3" => Ok(VoicePayload {
            bytes: bytes.to_vec(),
            encode_type: 7,
            sample_rate: None,
            playtime: None,
        }),
        "ogg" | "opus" => Ok(VoicePayload {
            bytes: bytes.to_vec(),
            encode_type: 8,
            sample_rate: None,
            playtime: None,
        }),
        _ => Err(AppError::BadRequest(
            "语音附件仅支持 WAV、PCM、SILK、AMR、MP3 或 OGG".into(),
        )),
    }
}

/// Parse the RIFF chunks instead of assuming a canonical 44-byte header.
/// Returns interleaved s16 samples and the source sample rate.
fn wav_pcm_mono_16(bytes: &[u8]) -> Option<(Vec<i16>, u32)> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits = 0u16;
    let mut data: Option<&[u8]> = None;
    while offset.checked_add(8)? <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        let start = offset + 8;
        let end = start.checked_add(size)?.min(bytes.len());
        if id == b"fmt " && end.saturating_sub(start) >= 16 {
            channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().ok()?);
            sample_rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().ok()?);
            bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().ok()?);
        } else if id == b"data" {
            data = Some(&bytes[start..end]);
        }
        offset = end.checked_add(size & 1)?;
    }
    if channels == 0 || sample_rate == 0 || bits != 16 {
        return None;
    }
    let data = data?;
    let channels = channels as usize;
    let frame_bytes = 2 * channels;
    if frame_bytes == 0 || data.len() < frame_bytes {
        return None;
    }
    let samples = data
        .chunks_exact(frame_bytes)
        .map(|frame| {
            let sum: i32 = frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|sample| i16::from_le_bytes(*sample) as i32)
                .sum();
            (sum / channels as i32) as i16
        })
        .collect();
    Some((samples, sample_rate))
}

fn resample_mono(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if samples.is_empty() || from == 0 || to == 0 || from == to {
        return samples.to_vec();
    }
    let output_len = (samples.len() as u64 * to as u64 / from as u64).max(1) as usize;
    let mut output = Vec::with_capacity(output_len);
    for index in 0..output_len {
        let position = index as f64 * from as f64 / to as f64;
        let left = position.floor() as usize;
        let right = (left + 1).min(samples.len() - 1);
        let fraction = position - left as f64;
        let value = samples[left] as f64 * (1.0 - fraction) + samples[right] as f64 * fraction;
        output.push(value.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16);
    }
    output
}

async fn upload(
    client: &Client,
    base: &str,
    token: &str,
    to_user_id: &str,
    data: &[u8],
    media_type: u8,
) -> AppResult<Uploaded> {
    let key = *Uuid::new_v4().as_bytes();
    let filekey = random_hex();
    let md5 = hex(&Md5::digest(data));
    let ciphertext = encrypt(data, &key);
    let value = weixin::post(
        client,
        base,
        token,
        "getuploadurl",
        json!({
            "filekey": filekey,
            "media_type": media_type,
            "to_user_id": to_user_id,
            "rawsize": data.len(),
            "rawfilemd5": md5,
            "filesize": ciphertext.len(),
            "no_need_thumb": true,
            "aeskey": hex(&key),
        }),
    )
    .await?;
    let url = upload_url(&value, &filekey)?;
    let cdn = media_client()?;
    let encrypt_query_param = post_ciphertext(&cdn, url, &ciphertext).await?;
    Ok(Uploaded {
        encrypt_query_param,
        aes_key: aes_key_base64(&key),
        aeskey_hex: hex(&key),
        cipher_size: ciphertext.len(),
        plain_size: data.len(),
        md5,
    })
}

fn upload_url(value: &Value, filekey: &str) -> AppResult<Url> {
    if let Some(raw) = value["upload_full_url"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        return trusted_cdn_url(raw);
    }
    let param = value["upload_param"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Process("微信没有返回上传地址".into()))?;
    let encoded = urlencoding::encode(param);
    trusted_cdn_url(&format!(
        "{CDN_BASE_URL}/upload?encrypted_query_param={encoded}&filekey={filekey}"
    ))
}

fn trusted_cdn_url(raw: &str) -> AppResult<Url> {
    let url = Url::parse(raw).map_err(|_| AppError::Process("微信返回了无效的媒体地址".into()))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || !(host == "weixin.qq.com" || host.ends_with(".weixin.qq.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|port| port != 443)
    {
        return Err(AppError::Process("微信返回了不受信任的媒体地址".into()));
    }
    Ok(url)
}

fn error_detail(response: &reqwest::Response) -> String {
    response
        .headers()
        .get("x-error-message")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect()
}

async fn post_ciphertext(client: &Client, url: Url, ciphertext: &[u8]) -> AppResult<String> {
    let mut last_error = String::from("媒体上传失败");
    for attempt in 1..=UPLOAD_ATTEMPTS {
        let response = client
            .post(url.clone())
            .timeout(MEDIA_TIMEOUT)
            .header("Content-Type", "application/octet-stream")
            .body(ciphertext.to_vec())
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                last_error = if error.is_timeout() {
                    "媒体上传超时".into()
                } else {
                    "媒体上传连接失败，请稍后重试".into()
                };
                if attempt < UPLOAD_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
                }
                continue;
            }
        };
        let status = response.status();
        let header_error = error_detail(&response);
        let param = response
            .headers()
            .get("x-encrypted-param")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if status.is_client_error() {
            let body = response.text().await.unwrap_or_default();
            let detail: String = if header_error.is_empty() {
                body.trim().chars().take(120).collect()
            } else {
                header_error
            };
            return Err(AppError::Process(if detail.is_empty() {
                format!("媒体上传失败（HTTP {}）", status.as_u16())
            } else {
                format!("媒体上传失败（HTTP {}：{detail}）", status.as_u16())
            }));
        }
        if status.is_success() && param.as_deref().is_some_and(|value| !value.is_empty()) {
            return Ok(param.unwrap());
        }
        let body = response.text().await.unwrap_or_default();
        let detail: String = if header_error.is_empty() {
            body.trim().chars().take(120).collect()
        } else {
            header_error
        };
        last_error = if detail.is_empty() {
            format!("媒体上传失败（HTTP {}）", status.as_u16())
        } else {
            format!("媒体上传失败（HTTP {}：{detail}）", status.as_u16())
        };
        if attempt < UPLOAD_ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
        }
    }
    Err(AppError::Process(last_error))
}

/// Download and decrypt one inbound image, voice, file, or video item.
/// Returns `None` for item types without downloadable media.
pub(crate) async fn download_item(
    _client: &Client,
    workspace: &Path,
    channel_id: Uuid,
    item: &Value,
    max_bytes: usize,
) -> AppResult<Option<ChannelMedia>> {
    let Some(kind) = inbound_kind(item) else {
        return Ok(None);
    };
    if kind == MediaKind::Voice
        && item["voice_item"]["text"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
        && encrypted_media(item, kind).is_none()
    {
        return Ok(None);
    }
    let Some(media) = encrypted_media(item, kind) else {
        return Ok(None);
    };
    let limit = max_bytes.min(MAX_INBOUND_BYTES);
    if limit == 0 {
        return Err(AppError::Process("附件超过单条消息的下载总量限制".into()));
    }
    let cdn = media_client()?;
    // AES-128-ECB adds up to one block of PKCS#7 padding, so a valid
    // plaintext at the exact limit can have a slightly larger ciphertext.
    let encrypted = download_media(&cdn, &media, limit.saturating_add(16)).await?;
    let plaintext = match media.aes_key.as_deref() {
        Some(key) => decrypt(&encrypted, &parse_aes_key(key)?)?,
        None if kind == MediaKind::Image => encrypted,
        None => {
            return Err(AppError::Process(format!(
                "微信没有返回{}的解密密钥",
                kind.label()
            )));
        }
    };
    if plaintext.len() > limit {
        return Err(AppError::Process(format!(
            "{}超过单条消息的剩余下载额度，未下载",
            kind.label(),
        )));
    }
    verify_inbound_md5(item, kind, &plaintext)?;
    save_inbound(workspace, channel_id, item, kind, &plaintext)
        .await
        .map(Some)
}

fn inbound_kind(item: &Value) -> Option<MediaKind> {
    match item["type"].as_u64() {
        Some(2) => Some(MediaKind::Image),
        Some(3) => Some(MediaKind::Voice),
        Some(4) => Some(MediaKind::File),
        Some(5) => Some(MediaKind::Video),
        _ => None,
    }
}

fn encrypted_media(item: &Value, kind: MediaKind) -> Option<EncryptedMedia> {
    let (media, item_key) = match kind {
        MediaKind::Image => (&item["image_item"]["media"], &item["image_item"]["aeskey"]),
        MediaKind::Voice => (&item["voice_item"]["media"], &Value::Null),
        MediaKind::File => (&item["file_item"]["media"], &Value::Null),
        MediaKind::Video => (&item["video_item"]["media"], &Value::Null),
    };
    let query = media["encrypt_query_param"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let full_url = media["full_url"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    if query.is_empty() && full_url.is_none() {
        return None;
    }
    let aes_key = item_key
        .as_str()
        .filter(|value| !value.is_empty())
        .or_else(|| media["aes_key"].as_str().filter(|value| !value.is_empty()))
        .map(str::to_owned);
    Some(EncryptedMedia {
        encrypt_query_param: query,
        aes_key,
        full_url,
    })
}

fn download_urls(media: &EncryptedMedia) -> AppResult<Vec<Url>> {
    let mut urls = Vec::new();
    if let Some(full_url) = media.full_url.as_deref() {
        match trusted_cdn_url(full_url) {
            Ok(url) => urls.push(url),
            Err(error) => tracing::warn!(%error, "ignoring untrusted WeChat full_url"),
        }
    }
    if !media.encrypt_query_param.is_empty() {
        let encoded = urlencoding::encode(&media.encrypt_query_param);
        urls.push(trusted_cdn_url(&format!(
            "{CDN_BASE_URL}/download?encrypted_query_param={encoded}"
        ))?);
    }
    if urls.is_empty() {
        return Err(AppError::Process("微信没有返回媒体下载地址".into()));
    }
    Ok(urls)
}

async fn download_media(
    client: &Client,
    media: &EncryptedMedia,
    limit: usize,
) -> AppResult<Vec<u8>> {
    let urls = download_urls(media)?;
    let mut last_error = String::from("媒体下载失败");
    for url in urls {
        for attempt in 1..=DOWNLOAD_ATTEMPTS {
            let response = client.get(url.clone()).timeout(MEDIA_TIMEOUT).send().await;
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    last_error = if error.is_timeout() {
                        "媒体下载超时".into()
                    } else {
                        "媒体下载连接失败".into()
                    };
                    if attempt < DOWNLOAD_ATTEMPTS {
                        tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
                    }
                    continue;
                }
            };
            let status = response.status();
            if status.is_client_error() {
                last_error = format!("媒体下载失败（HTTP {}）", status.as_u16());
                // A 4xx on `full_url` may mean this CDN edge cannot serve the
                // object; still try the protocol-defined encrypted-param URL.
                break;
            }
            if !status.is_success() {
                last_error = format!("媒体下载失败（HTTP {}）", status.as_u16());
                if attempt < DOWNLOAD_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
                }
                continue;
            }
            if response
                .content_length()
                .is_some_and(|size| size > limit as u64)
            {
                return Err(AppError::Process(
                    "附件超过单条消息的剩余下载额度，未下载".into(),
                ));
            }
            // Stream with a hard cap so a misbehaving edge cannot buffer
            // hundreds of megabytes before the size check below runs.
            use futures_util::StreamExt;
            let mut bytes = Vec::new();
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| AppError::Process("媒体下载中断".into()))?;
                if bytes.len().saturating_add(chunk.len()) > limit {
                    return Err(AppError::Process(
                        "附件超过单条消息的剩余下载额度，未下载".into(),
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            return Ok(bytes);
        }
    }
    Err(AppError::Process(last_error))
}

fn verify_inbound_md5(item: &Value, kind: MediaKind, plaintext: &[u8]) -> AppResult<()> {
    let expected = match kind {
        MediaKind::File => item["file_item"]["md5"].as_str(),
        MediaKind::Video => item["video_item"]["video_md5"].as_str(),
        _ => None,
    };
    if let Some(expected) = expected.filter(|value| !value.is_empty()) {
        let actual = hex(&Md5::digest(plaintext));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(AppError::Process("微信媒体校验失败，内容可能已损坏".into()));
        }
    }
    Ok(())
}

pub(super) fn inbound_directory(workspace: &Path, channel_id: Uuid) -> std::path::PathBuf {
    workspace
        .join("media")
        .join("inbound")
        .join(channel_id.to_string())
}

pub(super) async fn save_inbound(
    workspace: &Path,
    channel_id: Uuid,
    item: &Value,
    kind: MediaKind,
    plaintext: &[u8],
) -> AppResult<ChannelMedia> {
    let directory = inbound_directory(workspace, channel_id);
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|_| AppError::Process("无法保存渠道附件".into()))?;
    let original = match kind {
        MediaKind::File => item["file_item"]["file_name"].as_str(),
        _ => None,
    }
    .unwrap_or(match kind {
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::File => "file",
        MediaKind::Voice => "voice",
    });
    let stem = safe_stem(original);
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let (bytes, extension) = match kind {
        MediaKind::Voice => match silk_to_wav(plaintext, item) {
            Some(wav) => (wav, "wav".to_string()),
            None => (plaintext.to_vec(), "silk".to_string()),
        },
        MediaKind::Image => {
            let format = image::guess_format(plaintext)
                .map_err(|_| AppError::Process("收到的图片格式不受支持".into()))?;
            let extension = match format {
                image::ImageFormat::Png => "png",
                image::ImageFormat::Jpeg => "jpg",
                image::ImageFormat::WebP => "webp",
                image::ImageFormat::Gif => "gif",
                _ => return Err(AppError::Process("收到的图片格式不受支持".into())),
            };
            (plaintext.to_vec(), extension.to_string())
        }
        MediaKind::Video => (plaintext.to_vec(), "mp4".to_string()),
        MediaKind::File => {
            let extension = Path::new(original)
                .extension()
                .and_then(|value| value.to_str())
                .map(safe_extension)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "bin".into());
            (plaintext.to_vec(), extension)
        }
    };
    let path = directory.join(format!("{stem}-{suffix}.{extension}"));
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|_| AppError::Process("无法保存渠道附件".into()))?;
    Ok(ChannelMedia {
        path: path.to_string_lossy().into_owned(),
        kind,
    })
}

fn safe_stem(raw: &str) -> String {
    let name = Path::new(raw)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let filtered: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .take(80)
        .collect();
    let filtered = filtered.trim_matches(['.', ' ']).trim();
    if filtered.is_empty() {
        "file".into()
    } else {
        filtered.to_string()
    }
}

fn safe_extension(raw: &str) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(12)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn silk_to_wav(silk: &[u8], item: &Value) -> Option<Vec<u8>> {
    if !silk_codec::is_silk(silk) {
        return None;
    }
    let sample_rate = item["voice_item"]["sample_rate"]
        .as_u64()
        .filter(|value| matches!(*value, 8_000 | 12_000 | 16_000 | 24_000 | 48_000))
        .unwrap_or(24_000) as i32;
    let pcm = silk_codec::decode_silk(silk, sample_rate).ok()?;
    Some(pcm_to_wav(&pcm, sample_rate as u32))
}

fn pcm_to_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_size = pcm.len() as u32;
    let riff_size = 36u32.saturating_add(data_size);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_every_payload_into_the_next_block() {
        let key = [0x11; 16];
        assert_eq!(encrypt(&[], &key).len(), 16);
        assert_eq!(encrypt(&[0; 15], &key).len(), 16);
        assert_eq!(encrypt(&[0; 16], &key).len(), 32);
        assert_eq!(encrypt(&[0; 17], &key).len(), 32);
        assert_eq!(encrypt(&vec![0; 569_981], &key).len(), 569_984);
    }

    #[test]
    fn decrypts_every_padded_payload() {
        let key = [0x23; 16];
        for len in [0, 1, 15, 16, 17, 1024] {
            let data = vec![0x5a; len];
            assert_eq!(decrypt(&encrypt(&data, &key), &key).unwrap(), data);
        }
    }

    #[test]
    fn matches_reference_aes_128_ecb_vectors() {
        let key = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];
        assert_eq!(
            hex(&encrypt(b"hello, wechat", &key)),
            "54224905b70ebeb66cb61cc73ad4af4a"
        );
        assert_eq!(
            hex(&encrypt(b"1234567890abcdef", &key)),
            "191084649c37b44a12e9aa6765f171b9954f64f2e4e86e9eee82d20216684899"
        );
    }

    #[test]
    fn sends_the_aes_key_as_base64_of_its_hex_form() {
        let key = [0xab; 16];
        assert_eq!(
            STANDARD.decode(aes_key_base64(&key)).unwrap(),
            hex(&key).into_bytes()
        );
    }

    #[test]
    fn accepts_both_reference_key_encodings() {
        let key = [0xab; 16];
        assert_eq!(parse_aes_key(&hex(&key)).unwrap(), key);
        assert_eq!(parse_aes_key(&aes_key_base64(&key)).unwrap(), key);
        assert_eq!(
            parse_aes_key(&STANDARD.encode(key)).unwrap(),
            key,
            "base64(raw 16 bytes) is accepted for compatibility"
        );
    }

    #[test]
    fn only_trusts_wechat_cdn_urls() {
        assert!(trusted_cdn_url("https://novac2c.cdn.weixin.qq.com/c2c/upload?x=1").is_ok());
        assert!(trusted_cdn_url("https://weixin.qq.com/upload").is_ok());
        assert!(trusted_cdn_url("http://novac2c.cdn.weixin.qq.com/upload").is_err());
        assert!(trusted_cdn_url("https://evil.example.com/upload").is_err());
        assert!(trusted_cdn_url("https://weixin.qq.com.evil.example/upload").is_err());
        assert!(trusted_cdn_url("https://user@novac2c.cdn.weixin.qq.com/upload").is_err());
        assert!(trusted_cdn_url("https://novac2c.cdn.weixin.qq.com:8443/upload").is_err());
    }

    #[test]
    fn redirects_stay_on_wechat_media_origins() {
        for url in [
            "https://novac2c.cdn.weixin.qq.com/a",
            "https://mmbiz.qpic.cn/a",
        ] {
            assert!(trusted_redirect_url(&Url::parse(url).unwrap()), "{url}");
        }
        for url in [
            "https://evil.qq.com/a",
            "https://weixin.qq.com.evil.test/a",
            "http://novac2c.cdn.weixin.qq.com/a",
            "https://user@novac2c.cdn.weixin.qq.com/a",
            "https://novac2c.cdn.weixin.qq.com:8443/a",
        ] {
            assert!(!trusted_redirect_url(&Url::parse(url).unwrap()), "{url}");
        }
    }

    #[test]
    fn keeps_media_types_in_sync_with_the_wire_protocol() {
        assert_eq!(MediaKind::Image.media_type(), 1);
        assert_eq!(MediaKind::Video.media_type(), 2);
        assert_eq!(MediaKind::File.media_type(), 3);
        assert_eq!(MediaKind::Voice.media_type(), 4);
    }

    #[test]
    fn sanitizes_inbound_names_without_allowing_traversal() {
        assert_eq!(safe_stem("../../etc/passwd"), "passwd");
        assert_eq!(safe_stem("报告:v1.pdf"), "报告_v1");
        assert_eq!(safe_stem("..."), "file");
        assert_eq!(safe_extension("../PDF"), "pdf");
    }

    #[test]
    fn converts_wav_voice_to_tencent_silk() {
        let pcm = vec![0u8; 480 * 2];
        let wav = pcm_to_wav(&pcm, 24_000);
        let voice = prepare_voice("voice.wav", &wav).unwrap();
        assert_eq!(voice.encode_type, 6);
        assert_eq!(voice.sample_rate, Some(24_000));
        assert_eq!(voice.playtime, Some(20));
        assert!(silk_codec::is_silk(&voice.bytes));
    }

    #[test]
    fn parses_wav_chunks_and_resamples_to_the_silk_rate() {
        let source = vec![0i16; 800];
        let resampled = resample_mono(&source, 16_000, 24_000);
        assert_eq!(resampled.len(), 1_200);
        let pcm = resampled
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        let wav = pcm_to_wav(&pcm, 24_000);
        let (parsed, rate) = wav_pcm_mono_16(&wav).unwrap();
        assert_eq!(rate, 24_000);
        assert_eq!(parsed, resampled);
    }

    #[test]
    fn prioritizes_full_url_and_keeps_the_encrypted_param_fallback() {
        let media = EncryptedMedia {
            encrypt_query_param: "encrypted param".into(),
            aes_key: None,
            full_url: Some("https://novac2c.cdn.weixin.qq.com/c2c/download?x=1".into()),
        };
        let urls = download_urls(&media).unwrap();
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].host_str(), Some("novac2c.cdn.weixin.qq.com"));
        assert!(urls[0].as_str().contains("x=1"));
        assert!(
            urls[1]
                .as_str()
                .contains("encrypted_query_param=encrypted%20param")
        );
    }

    #[test]
    fn builds_a_valid_mono_pcm_wav_header() {
        let wav = pcm_to_wav(&[0; 480], 24_000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 480);
        let (samples, rate) = wav_pcm_mono_16(&wav).unwrap();
        assert_eq!((samples.len(), rate), (240, 24_000));
        assert_eq!(samples.len() as u64 * 1_000 / rate as u64, 10);
    }

    #[test]
    fn extracts_media_fields_and_uses_the_image_specific_key() {
        let item = json!({
            "type": 2,
            "image_item": {
                "aeskey": "00112233445566778899aabbccddeeff",
                "media": {
                    "encrypt_query_param": "param",
                    "aes_key": STANDARD.encode("fallback"),
                    "full_url": "https://novac2c.cdn.weixin.qq.com/c2c/download?x=1"
                }
            }
        });
        let media = encrypted_media(&item, MediaKind::Image).unwrap();
        assert_eq!(media.encrypt_query_param, "param");
        assert_eq!(
            media.aes_key.as_deref(),
            Some("00112233445566778899aabbccddeeff")
        );
        assert!(media.full_url.is_some());
    }
}
