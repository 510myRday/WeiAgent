use crate::{
    error::{AppError, AppResult},
    llm::types::StreamEvent,
};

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
        assert!(openai_finish_event("length")
            .unwrap_err()
            .to_string()
            .contains("token limit"));
        assert!(openai_finish_event("content_filter").is_err());
    }
}
