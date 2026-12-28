#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: String,
    event: Option<String>,
    data: Vec<String>,
    after_cr: bool,
}

impl SseDecoder {
    fn flush(&mut self) -> Option<SseEvent> {
        if self.event.is_none() && self.data.is_empty() {
            return None;
        }
        let event = SseEvent {
            event: self.event.take(),
            data: match self.data.as_mut_slice() {
                [one] => std::mem::take(one),
                many => many.join("\n"),
            },
        };
        self.data.clear();
        Some(event)
    }

    fn decode_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.flush();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.find(':') {
            Some(index) => {
                let value = line.get(index.saturating_add(1)..).unwrap_or_default();
                let field = line.get(..index).unwrap_or(line);
                (field, value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
        None
    }

    pub fn feed(&mut self, mut chunk: &str) -> Vec<SseEvent> {
        // Incident: a chunk ending between `\r` and `\n` read the `\n` as a blank line, which sent
        // the event off before its data arrived.
        if self.after_cr && !chunk.is_empty() {
            self.after_cr = false;
            chunk = chunk.strip_prefix('\n').unwrap_or(chunk);
        }

        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.push_str(chunk);
        let mut events = Vec::new();
        let mut start = 0;
        while let Some(rest) = buffer.get(start..)
            && let Some(break_index) = rest.find(['\r', '\n'])
        {
            let mut next_index = break_index.saturating_add(1);
            let cr = rest.as_bytes().get(break_index) == Some(&b'\r');
            self.after_cr = cr && next_index == rest.len();
            if cr && rest.as_bytes().get(next_index) == Some(&b'\n') {
                next_index = next_index.saturating_add(1);
            }
            events.extend(self.decode_line(rest.get(..break_index).unwrap_or_default()));
            start = start.saturating_add(next_index);
        }
        buffer.drain(..start);
        self.buffer = buffer;
        events
    }

    pub fn finish(&mut self) -> Vec<SseEvent> {
        self.after_cr = false;
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            events.extend(self.decode_line(line.trim_end_matches(['\r', '\n'])));
        }
        events.extend(self.flush());
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_events_on_blank_lines() {
        let mut decoder = SseDecoder::default();
        let mut events =
            decoder.feed("event: message_start\ndata: {\"a\":1}\n\nevent: ping\ndata: {}\n\n");
        events.extend(decoder.finish());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.as_deref(), Some("message_start"));
        assert_eq!(events[0].data, "{\"a\":1}");
    }
    #[test]
    fn joins_multiline_data_and_handles_crlf() {
        let mut decoder = SseDecoder::default();
        let mut events = decoder.feed("data: one\r\ndata: two\r\n\r\n");
        assert_eq!(events[0].data, "one\ntwo");
        events.extend(decoder.finish());
    }
    #[test]
    fn a_data_line_split_across_chunks_arrives_whole() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.feed("data: ab").is_empty());
        let events = decoder.feed("c\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "abc");
        assert!(decoder.feed("data: x\r").is_empty());
        assert_eq!(decoder.feed("\r")[0].data, "x");
    }
    #[test]
    fn a_crlf_stream_reads_the_same_wherever_a_chunk_ends() {
        let stream = "event: message_start\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\nevent: ping\r\ndata: {}\r\n\r\n";
        let read = |chunks: &[&str]| {
            let mut decoder = SseDecoder::default();
            let mut events: Vec<_> = chunks.iter().flat_map(|s| decoder.feed(s)).collect();
            events.extend(decoder.finish());
            events
        };
        let whole = read(&[stream]);
        assert_eq!(whole.len(), 2);
        for cut in 0..=stream.len() {
            let (head, tail) = stream.split_at(cut);
            assert_eq!(read(&[head, "", tail]), whole, "cut at {cut}");
        }
        assert_eq!(read(&["data: a\r", "\n", "\n", "data: b"]).len(), 2);
        for ending in ["\r\n\r\n", "\r\n\r", "\r\r"] {
            let mut decoder = SseDecoder::default();
            let events = decoder.feed(&format!("data: x{ending}"));
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].data, "x");
            assert!(decoder.feed("").is_empty());
            assert_eq!(decoder.feed("\ndata: y\n\n")[0].data, "y");
        }
    }
    #[test]
    fn trailing_event_without_blank_line_flushes_on_finish() {
        let mut decoder = SseDecoder::default();
        let mut events = decoder.feed("data: tail");
        events.extend(decoder.finish());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "tail");
    }
}
