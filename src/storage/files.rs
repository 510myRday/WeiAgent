use std::path::Path;

use serde::de::DeserializeOwned;
use tokio::fs;

use crate::{error::AppResult, fsutil};

pub(super) async fn ensure_text_file(path: &Path, content: String) -> AppResult<()> {
    match fs::metadata(path).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fsutil::write_atomic(path, content).await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub(super) async fn read_json<T: DeserializeOwned>(path: &Path) -> AppResult<T> {
    let content = fs::read_to_string(path).await?;
    Ok(serde_json::from_str(&content)?)
}
