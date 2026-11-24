//! Elephant's protobuf messages (`proto/*.proto`, package `pb`), encoded and
//! decoded by hand: they are a handful of strings, ints and repeated
//! strings, so a few dozen lines replace a protobuf toolchain.

/// Request types (the first header byte).
pub const REQ_QUERY: u8 = 0;
pub const REQ_ACTIVATE: u8 = 1;
pub const REQ_SUBSCRIBE: u8 = 2;
pub const REQ_PROVIDER_STATE: u8 = 4;

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn tag(&mut self, field: u32, wire: u32) {
        self.varint(((field << 3) | wire) as u64);
    }
    fn string(&mut self, field: u32, s: &str) {
        if !s.is_empty() {
            self.tag(field, 2);
            self.varint(s.len() as u64);
            self.0.extend_from_slice(s.as_bytes());
        }
    }
    fn strings(&mut self, field: u32, list: &[String]) {
        for s in list {
            self.tag(field, 2);
            self.varint(s.len() as u64);
            self.0.extend_from_slice(s.as_bytes());
        }
    }
    fn int(&mut self, field: u32, v: i32) {
        if v != 0 {
            self.tag(field, 0);
            // int32: negative values are sign-extended to 64 bits.
            self.varint(v as i64 as u64);
        }
    }
    fn bool(&mut self, field: u32, v: bool) {
        if v {
            self.tag(field, 0);
            self.varint(1);
        }
    }
}

/// One field of a message being read.
enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.data.get(self.pos)?;
            self.pos += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }
    fn next(&mut self) -> Option<Option<(u32, Value<'a>)>> {
        if self.pos >= self.data.len() {
            return Some(None);
        }
        let key = self.varint()?;
        let (field, wire) = ((key >> 3) as u32, key & 7);
        let value = match wire {
            0 => Value::Varint(self.varint()?),
            1 => {
                self.pos += 8;
                Value::Varint(0)
            }
            2 => {
                let len = self.varint()? as usize;
                let bytes = self.data.get(self.pos..self.pos.checked_add(len)?)?;
                self.pos += len;
                Value::Bytes(bytes)
            }
            5 => {
                self.pos += 4;
                Value::Varint(0)
            }
            _ => return None,
        };
        Some(Some((field, value)))
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryRequest {
    pub providers: Vec<String>,
    pub query: String,
    pub maxresults: i32,
    pub exactsearch: bool,
}

impl QueryRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.strings(1, &self.providers);
        w.string(2, &self.query);
        w.int(3, self.maxresults);
        w.bool(4, self.exactsearch);
        w.0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivateRequest {
    pub provider: String,
    pub identifier: String,
    pub action: String,
    pub query: String,
    pub arguments: String,
    pub single: bool,
}

impl ActivateRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.string(1, &self.provider);
        w.string(2, &self.identifier);
        w.string(3, &self.action);
        w.string(4, &self.query);
        w.string(5, &self.arguments);
        w.bool(6, self.single);
        w.0
    }
}

pub fn subscribe_request(provider: &str) -> Vec<u8> {
    let mut w = Writer::default();
    w.string(2, provider);
    w.0
}

pub fn provider_state_request(provider: &str) -> Vec<u8> {
    let mut w = Writer::default();
    w.string(1, provider);
    w.0
}

/// A query result (`QueryResponse.Item`, plus the response's `qid`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub identifier: String,
    pub text: String,
    pub subtext: String,
    pub icon: String,
    pub provider: String,
    pub score: i32,
    pub preview: String,
    pub preview_type: String,
    pub state: Vec<String>,
    pub actions: Vec<String>,
    pub qid: i32,
}

impl Item {
    fn decode(data: &[u8]) -> Option<Item> {
        let mut item = Item::default();
        let mut r = Reader::new(data);
        while let Some((field, value)) = r.next()? {
            match (field, value) {
                (1, Value::Bytes(b)) => item.identifier = text(b),
                (2, Value::Bytes(b)) => item.text = text(b),
                (3, Value::Bytes(b)) => item.subtext = text(b),
                (4, Value::Bytes(b)) => item.icon = text(b),
                (5, Value::Bytes(b)) => item.provider = text(b),
                (6, Value::Varint(v)) => item.score = v as i32,
                (10, Value::Bytes(b)) => item.preview = text(b),
                (11, Value::Bytes(b)) => item.preview_type = text(b),
                (12, Value::Bytes(b)) => item.state.push(text(b)),
                (13, Value::Bytes(b)) => item.actions.push(text(b)),
                _ => {}
            }
        }
        Some(item)
    }

    pub fn has_state(&self, state: &str) -> bool {
        self.state.iter().any(|s| s == state)
    }
}

/// Decodes a `QueryResponse` into its item (with `qid`).
pub fn decode_query_response(data: &[u8]) -> Option<Item> {
    let mut item = None;
    let mut qid = 0;
    let mut r = Reader::new(data);
    while let Some((field, value)) = r.next()? {
        match (field, value) {
            (2, Value::Bytes(b)) => item = Item::decode(b),
            (3, Value::Varint(v)) => qid = v as i32,
            _ => {}
        }
    }
    let mut item = item?;
    item.qid = qid;
    Some(item)
}

/// `SubscribeResponse.value`.
pub fn decode_subscribe_response(data: &[u8]) -> Option<String> {
    let mut r = Reader::new(data);
    let mut value = String::new();
    while let Some((field, v)) = r.next()? {
        if let (2, Value::Bytes(b)) = (field, v) {
            value = text(b);
        }
    }
    Some(value)
}

/// `ProviderStateResponse`: (actions, provider).
pub fn decode_provider_state(data: &[u8]) -> Option<(Vec<String>, String)> {
    let mut r = Reader::new(data);
    let (mut actions, mut provider) = (Vec::new(), String::new());
    while let Some((field, v)) = r.next()? {
        match (field, v) {
            (2, Value::Bytes(b)) => actions.push(text(b)),
            (3, Value::Bytes(b)) => provider = text(b),
            _ => {}
        }
    }
    Some((actions, provider))
}

/// A request frame: type, format 0 (protobuf), big-endian length, payload.
pub fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 6);
    out.push(kind);
    out.push(0);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes an item the way elephant does, for the round trip.
    fn encode_item(item: &Item) -> Vec<u8> {
        let mut w = Writer::default();
        w.string(1, &item.identifier);
        w.string(2, &item.text);
        w.string(3, &item.subtext);
        w.string(4, &item.icon);
        w.string(5, &item.provider);
        w.int(6, item.score);
        w.string(10, &item.preview);
        w.string(11, &item.preview_type);
        w.strings(12, &item.state);
        w.strings(13, &item.actions);
        let inner = w.0;
        let mut w = Writer::default();
        w.string(1, "fire");
        w.tag(2, 2);
        w.varint(inner.len() as u64);
        w.0.extend_from_slice(&inner);
        w.int(3, item.qid);
        w.0
    }

    #[test]
    fn query_response_round_trip() {
        let item = Item {
            identifier: "firefox.desktop".into(),
            text: "Firefox — Ünïcode".into(),
            subtext: "Web Browser".into(),
            icon: "firefox".into(),
            provider: "desktopapplications".into(),
            score: -5,
            preview: String::new(),
            preview_type: "file".into(),
            state: vec!["unpinned".into(), "history".into()],
            actions: vec!["start".into(), "pin".into()],
            qid: 300,
        };
        assert_eq!(decode_query_response(&encode_item(&item)), Some(item));
    }

    #[test]
    fn query_request_bytes() {
        let req = QueryRequest {
            providers: vec!["calc".into()],
            query: "1+1".into(),
            maxresults: 50,
            exactsearch: true,
        };
        assert_eq!(
            req.encode(),
            [
                10, 4, b'c', b'a', b'l', b'c', 18, 3, b'1', b'+', b'1', 24, 50, 32, 1
            ]
        );
        assert_eq!(frame(REQ_QUERY, &[1, 2])[..6], [0, 0, 0, 0, 0, 2]);
    }

    #[test]
    fn truncated_input_is_rejected() {
        assert_eq!(decode_query_response(&[18, 10, 1]), None);
    }
}
