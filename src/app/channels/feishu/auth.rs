use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::path::Path as FilePath;

fn invalid() -> AppError {
    AppError::Process("无法读取飞书凭据，请重新填写 App Secret".into())
}

// Separate the key from SQLite. As with settings, the private data directory
// must be protected: a full copy of the directory also contains this key.
async fn key(root: &FilePath, create: bool) -> AppResult<LessSafeKey> {
    static LOCK: Mutex<()> = Mutex::const_new(());
    let _guard = LOCK.lock().await;
    let path = root.join(".channel-key");
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
            let mut bytes = vec![0u8; 32];
            SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| invalid())?;
            crate::fsutil::write_atomic(&path, &bytes).await?;
            bytes
        }
        _ => return Err(invalid()),
    };
    Ok(LessSafeKey::new(
        UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| invalid())?,
    ))
}

pub(super) async fn seal(root: &FilePath, id: Uuid, value: &str) -> AppResult<String> {
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| invalid())?;
    let mut bytes = value.as_bytes().to_vec();
    key(root, true)
        .await?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(id.as_bytes()),
            &mut bytes,
        )
        .map_err(|_| invalid())?;
    Ok(STANDARD.encode([nonce.as_slice(), bytes.as_slice()].concat()))
}

pub(super) async fn open(root: &FilePath, id: Uuid, value: &str) -> AppResult<String> {
    let mut bytes = STANDARD.decode(value).map_err(|_| invalid())?;
    let (nonce, payload) = bytes.split_at_mut_checked(12).ok_or_else(invalid)?;
    let data = key(root, false)
        .await?
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
            Aad::from(id.as_bytes()),
            payload,
        )
        .map_err(|_| invalid())?;
    String::from_utf8(data.to_vec()).map_err(|_| invalid())
}
