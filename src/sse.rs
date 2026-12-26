//! Splits a byte stream into server-sent events.

/// The largest accepted event. The last one of a response repeats its complete output.
const EVENT_BYTES: usize = 32 * 1024 * 1024;

/// Keeps what is incomplete between two reads. An event counts only once its blank line has arrived.
#[derive(Default)]
pub struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    started: bool,
    /// The last line ended with a carriage return, so a line feed right after it belongs to that ending.
    carriage_return: bool,
}

#[derive(Debug)]
pub struct TooLarge;

impl Decoder {
    /// Calls `event` with the data of every event that these bytes complete.
    pub fn push(&mut self, mut bytes: &[u8], event: &mut dyn FnMut(&[u8])) -> Result<(), TooLarge> {
        while let Some(first) = bytes.first() {
            if std::mem::take(&mut self.carriage_return) && *first == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            let end = bytes.iter().position(|byte| matches!(byte, b'\n' | b'\r'));
            let piece = &bytes[..end.unwrap_or(bytes.len())];
            if self.line.len() + self.data.len() + piece.len() > EVENT_BYTES {
                return Err(TooLarge);
            }
            self.line.extend_from_slice(piece);
            let Some(end) = end else { break };
            self.carriage_return = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
            self.end_line(event);
        }
        Ok(())
    }

    fn end_line(&mut self, event: &mut dyn FnMut(&[u8])) {
        let mut line = self.line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix("\u{feff}".as_bytes()).unwrap_or(line);
        }
        if line.is_empty() {
            if std::mem::take(&mut self.has_data) {
                event(&self.data);
            }
            self.data.clear();
        } else if let Some(value) = line.strip_prefix(b"data")
            && matches!(value.first(), None | Some(b':'))
        {
            if std::mem::replace(&mut self.has_data, true) {
                self.data.push(b'\n');
            }
            let value = value.strip_prefix(b":").unwrap_or(value);
            self.data.extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
        }
        self.line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(pieces: &[&[u8]]) -> Vec<String> {
        let (mut decoder, mut events) = (Decoder::default(), Vec::new());
        for piece in pieces {
            let mut keep = |data: &[u8]| events.push(String::from_utf8(data.to_vec()).unwrap());
            decoder.push(piece, &mut keep).unwrap();
        }
        events
    }

    #[test]
    fn events_survive_any_split() {
        for ending in ["\n", "\r\n", "\r"] {
            let stream = [
                "\u{feff}event: greeting",
                "data: {\"a\":\"é\u{1f980}\"}",
                "",
                ": a comment that keeps the connection open",
                "",
                "id: 7",
                "retry: 10",
                "data:first",
                "data",
                "data:  third",
                "ignored: x",
                "",
                "data: last",
                "",
                "",
            ]
            .join(ending);
            let expected = ["{\"a\":\"é\u{1f980}\"}", "first\n\n third", "last"];
            let bytes = stream.as_bytes();
            assert_eq!(decode(&[bytes]), expected, "{ending:?}");
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(decode(&single), expected, "{ending:?}");
            for split in 0..=bytes.len() {
                let (first, second) = bytes.split_at(split);
                assert_eq!(decode(&[first, second]), expected, "{ending:?} split at {split}");
            }
        }
    }

    #[test]
    fn an_event_without_its_blank_line_is_never_delivered() {
        assert!(decode(&[b"data: {\"type\":\"response.completed\"}\n"]).is_empty());
        assert!(decode(&[b"data: cut o"]).is_empty());
        assert!(decode(&[b"event: nothing\n\n"]).is_empty());
    }

    #[test]
    fn an_event_is_bounded_however_it_arrives() {
        let mut decoder = Decoder::default();
        let piece = vec![b'x'; EVENT_BYTES / 4];
        decoder.push(b"data:", &mut |_| {}).unwrap();
        for _ in 0..3 {
            decoder.push(&piece, &mut |_| {}).unwrap();
        }
        assert!(decoder.push(&piece, &mut |_| {}).is_err());

        // Many short lines of one event count together.
        let mut decoder = Decoder::default();
        let line = [&b"data:"[..], &vec![b'x'; EVENT_BYTES / 8], b"\n"].concat();
        let taken = (0..10).take_while(|_| decoder.push(&line, &mut |_| {}).is_ok()).count();
        assert_eq!(taken, 7);

        // Each event has the whole allowance.
        let mut decoder = Decoder::default();
        for _ in 0..10 {
            decoder.push(&line, &mut |_| {}).unwrap();
            decoder.push(b"\n", &mut |data| assert_eq!(data.len(), EVENT_BYTES / 8)).unwrap();
        }
    }
}
