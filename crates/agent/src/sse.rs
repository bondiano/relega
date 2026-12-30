//! Zero-dependency incremental Server-Sent Events (SSE) parser for LLM streaming responses.

use std::mem::take;

/// One decoded Server-Sent Event frame (`event:` + joined `data:` lines).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    /// Optional `event:` field name (e.g. `"content_block_delta"` in Anthropic streams).
    pub event: Option<String>,
    /// Joined `data:` payload lines separated by `\n`.
    pub data: String,
}

/// Incremental UTF-8 line-buffered SSE parser tolerant of arbitrary TCP chunk boundaries.
#[derive(Debug, Default)]
pub struct SseParser {
    raw_buf: Vec<u8>,
    event_name: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    /// Construct an empty incremental SSE parser.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a raw byte chunk from an HTTP response stream and return any completed SSE events.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.raw_buf.extend_from_slice(chunk);
        let mut out = Vec::new();

        while let Some(pos) = self.raw_buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.raw_buf.drain(..=pos).collect();
            if line_bytes.last() == Some(&b'\n') {
                let _ = line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                let _ = line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(ev) = self.process_line(&line) {
                out.push(ev);
            }
        }

        out
    }

    /// Flush any remaining buffered line/event when the HTTP response stream hits EOF.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if !self.raw_buf.is_empty() {
            let mut tail = take(&mut self.raw_buf);
            if tail.last() == Some(&b'\r') {
                let _ = tail.pop();
            }
            let line = String::from_utf8_lossy(&tail);
            let _ = self.process_line(&line);
        }
        self.dispatch_current()
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch_current();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, rest) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        if field == "event" {
            self.event_name = Some(rest.to_owned());
        } else if field == "data" {
            self.data_lines.push(rest.to_owned());
        }
        None
    }

    fn dispatch_current(&mut self) -> Option<SseEvent> {
        if self.data_lines.is_empty() && self.event_name.is_none() {
            return None;
        }
        let event = self.event_name.take();
        let data = take(&mut self.data_lines).join("\n");
        if data.is_empty() && event.is_none() {
            return None;
        }
        Some(SseEvent { event, data })
    }
}

#[cfg(test)]
mod tests {
    use std::slice;

    use super::*;

    #[test]
    fn parses_split_utf8_and_crlf_chunks() {
        let payload = b": keep-alive\r\nevent: delta\r\ndata: {\"t\":\"\xD0\x9F\xD1\x80\xD0\xB8\xD0\xB2\xD0\xB5\xD1\x82\"}\r\n\r\ndata: [DONE]\n\n";
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for byte in payload {
            events.extend(parser.push(slice::from_ref(byte)));
        }
        if let Some(ev) = parser.finish() {
            events.push(ev);
        }
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.as_deref(), Some("delta"));
        assert_eq!(events[0].data, "{\"t\":\"Привет\"}");
        assert_eq!(events[1].event, None);
        assert_eq!(events[1].data, "[DONE]");
    }
}
