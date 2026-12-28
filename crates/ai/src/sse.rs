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

    pub fn feed(&mut self, chunk: &str) -> Vec<SseEvent> {
        // Incident: a chunk ending between `\r` and `\n` read the `\n` as a blank line, which sent
        // the event off before its data arrived.
        let after_cr = self.after_cr;
        if !chunk.is_empty() {
            self.after_cr = chunk.ends_with('\r');
        }
        let chunk = match chunk.strip_prefix('\n') {
            Some(rest) if after_cr => rest,
            _ => chunk,
        };
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.push_str(chunk);
        let mut events = Vec::new();
        let mut start = 0;
        while let Some(rest) = buffer.get(start..)
            && let Some(break_index) = rest.find(['\r', '\n'])
        {
            let mut next_index = break_index.saturating_add(1);
            if rest.as_bytes().get(break_index) == Some(&b'\r')
                && rest.as_bytes().get(next_index) == Some(&b'\n')
            {
                next_index = next_index.saturating_add(1);
            }
            if let Some(event) = self.decode_line(rest.get(..break_index).unwrap_or_default()) {
                events.push(event);
            }
            start = start.saturating_add(next_index);
        }
        buffer.drain(..start);
        self.buffer = buffer;
        events
    }

    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            if let Some(event) = self.decode_line(line.trim_end_matches(['\r', '\n'])) {
                events.push(event);
            }
        }
        if let Some(event) = self.flush() {
            events.push(event);
        }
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
        events.extend(decoder.finish());
        assert_eq!(events[0].data, "one\ntwo");
    }

    #[test]
    fn a_data_line_split_across_chunks_arrives_whole() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.feed("data: ab").is_empty());
        let events = decoder.feed("c\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "abc");
    }

    #[test]
    fn a_crlf_stream_reads_the_same_wherever_a_chunk_ends() {
        let stream = "event: message_start\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\nevent: ping\r\ndata: {}\r\n\r\n";
        let read = |chunks: &[&str]| {
            let mut decoder = SseDecoder::default();
            let mut events: Vec<SseEvent> = chunks
                .iter()
                .flat_map(|chunk| decoder.feed(chunk))
                .collect();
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
