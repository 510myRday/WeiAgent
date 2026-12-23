use std::borrow::Cow;

use crate::{
    error::{AppError, AppResult},
    llm::types::{MAX_LLM_RESPONSE_BYTES, StreamEvent},
};

/// Only a line spanning multiple HTTP chunks needs storage. A complete line
/// borrows the current chunk, and no previously scanned bytes are searched again.
#[derive(Default)]
pub(super) struct SseLines {
    pending: Vec<u8>,
}

impl SseLines {
    pub fn decode<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> impl Iterator<Item = AppResult<Cow<'a, str>>> {
        chunk.split_inclusive(|&b| b == b'\n').filter_map(|piece| {
            let complete = piece.ends_with(b"\n");
            let bytes = piece.strip_suffix(b"\n").unwrap_or(piece);
            if self.pending.len().saturating_add(bytes.len()) > MAX_LLM_RESPONSE_BYTES {
                return Some(Err(AppError::Llm(format!(
                    "SSE line exceeded {MAX_LLM_RESPONSE_BYTES} bytes"
                ))));
            }
            if complete && self.pending.is_empty() {
                return Some(decode_line(bytes).map(Cow::Borrowed));
            }
            self.pending.extend_from_slice(bytes);
            if !complete {
                return None;
            }
            let mut line = std::mem::take(&mut self.pending);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            Some(String::from_utf8(line).map(Cow::Owned).map_err(|error| {
                AppError::Llm(format!("invalid SSE UTF-8: {}", error.utf8_error()))
            }))
        })
    }

    pub fn finish(&self) -> AppResult<Option<&str>> {
        if self.pending.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        decode_line(&self.pending).map(Some)
    }
}

fn decode_line(bytes: &[u8]) -> AppResult<&str> {
    std::str::from_utf8(bytes.strip_suffix(b"\r").unwrap_or(bytes))
        .map_err(|error| AppError::Llm(format!("invalid SSE UTF-8: {error}")))
}

/// OpenAI-compatible providers usually use `null` while a stream is still
/// open. A few gateways (e.g. SenseNova) emit an empty string instead.
pub fn meaningful_finish_reason(reason: Option<&str>) -> Option<&str> {
    reason.map(str::trim).filter(|value| !value.is_empty())
}

pub fn openai_finish_event(reason: &str) -> AppResult<StreamEvent> {
    match reason.trim() {
        "stop" => Ok(StreamEvent::Finished),
        "tool_calls" | "function_call" => Ok(StreamEvent::FinishedWithToolCalls),
        "length" => Err(AppError::Llm(
            "OpenAI response stopped because the token limit was reached".to_string(),
        )),
        "content_filter" => Err(AppError::Llm(
            "OpenAI response was stopped by content filtering".to_string(),
        )),
        other => Err(AppError::Llm(format!(
            "OpenAI response ended with unsupported finish_reason {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_boundaries_do_not_change_lines_or_split_utf8() {
        let input = "data: 你好\r\n\ndata: done\nlast".as_bytes();
        for width in 1..=input.len() {
            let mut decoder = SseLines::default();
            let mut lines = Vec::new();
            for chunk in input.chunks(width) {
                for line in decoder.decode(chunk) {
                    lines.push(line.unwrap().into_owned());
                }
            }
            assert_eq!(lines, ["data: 你好", "", "data: done"]);
            assert_eq!(decoder.finish().unwrap(), Some("last"));
        }
    }

    #[test]
    fn rejects_invalid_utf8_at_newline_and_eof() {
        let mut decoder = SseLines::default();
        assert!(decoder.decode(&[0xff]).next().is_none());
        assert!(decoder.finish().is_err());
        assert!(decoder.decode(b"\n").next().unwrap().is_err());
    }

    #[test]
    fn empty_finish_reason_is_ignored_like_null() {
        // SenseNova emits finish_reason:"" on intermediate reasoning/content chunks.
        assert!(meaningful_finish_reason(Some("")).is_none());
        assert!(meaningful_finish_reason(Some("   ")).is_none());
        assert_eq!(meaningful_finish_reason(Some("stop")), Some("stop"));
    }

    #[test]
    fn maps_openai_finish_reasons_to_stream_events_or_errors() {
        assert!(matches!(
            openai_finish_event("stop").unwrap(),
            StreamEvent::Finished
        ));
        assert!(matches!(
            openai_finish_event("tool_calls").unwrap(),
            StreamEvent::FinishedWithToolCalls
        ));
        assert!(
            openai_finish_event("length")
                .unwrap_err()
                .to_string()
                .contains("token limit")
        );
        assert!(openai_finish_event("content_filter").is_err());
    }
}
