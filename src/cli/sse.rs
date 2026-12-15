use crate::error::{AppError, AppResult};

#[derive(Default)]
pub(super) struct EventDecoder {
    pending: Vec<u8>,
    name: String,
    data: Vec<String>,
}

impl EventDecoder {
    pub fn push(&mut self, chunk: &[u8]) {
        self.pending.extend_from_slice(chunk);
    }

    pub fn next_event(&mut self) -> AppResult<Option<(String, String)>> {
        while let Some(newline) = self.pending.iter().position(|byte| *byte == b'\n') {
            // Decode complete lines so a network chunk cannot split a UTF-8 character.
            let line = self.pending.drain(..=newline).collect::<Vec<_>>();
            let line = std::str::from_utf8(&line)
                .map_err(|error| {
                    AppError::Process(format!("invalid UTF-8 in run events: {error}"))
                })?
                .trim_end_matches('\n')
                .trim_end_matches('\r');
            if line.is_empty() {
                let name = std::mem::take(&mut self.name);
                if !self.data.is_empty() {
                    let data = std::mem::take(&mut self.data).join("\n");
                    return Ok(Some((
                        if name.is_empty() {
                            "message".to_string()
                        } else {
                            name
                        },
                        data,
                    )));
                }
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.name = value.to_string(),
                "data" => self.data.push(value.to_string()),
                _ => {}
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_fragmented_unicode_and_multiline_data_without_trimming() {
        let input = "event: delta\r\ndata: {\"text\":\"你好😀\"}\r\n\r\nevent: error\ndata:  first \ndata: second\n\nevent: done\ndata:\n\n";
        let mut decoder = EventDecoder::default();
        let mut events = Vec::new();
        for byte in input.as_bytes() {
            decoder.push(&[*byte]);
            while let Some(event) = decoder.next_event().unwrap() {
                events.push(event);
            }
        }
        assert_eq!(
            events,
            vec![
                ("delta".to_string(), "{\"text\":\"你好😀\"}".to_string()),
                ("error".to_string(), " first \nsecond".to_string()),
                ("done".to_string(), String::new()),
            ]
        );
    }
}
