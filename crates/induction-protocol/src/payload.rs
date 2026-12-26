//! Opaque payloads: one acc variant value carried as BYTES, through a wire that is
//! otherwise `serde_json::Value`.
//!
//! The problem this solves is one sentence long: `serde_json::Value` has no
//! byte-string variant, so a peer that speaks the binary codec cannot put real bytes in a
//! frame — and base64 is not a rounding error, it is a third of the payload.
//!
//! ## Two spellings of one thing
//!
//! An opaque payload has exactly TWO spellings, and which one a frame uses is
//! decided by the frame's CODEC, never by configuration:
//!
//! - **JSON** (`Encoding::Json`): `{"$acc": "<base64>"}` — a map whose only key
//!   is [`ACC_PAYLOAD_KEY`]. JSON has no binary, so text is the only option.
//! - **acc** (`Encoding::Acc`): a **variant bytes cell** (type nibble 7), the
//!   bytes themselves. No marker, no base64, no expansion.
//!
//! The marker is therefore not a wart: it is the JSON *mapping* of a bytes
//! field, the same way protobuf's JSON mapping spells `bytes` as base64 and its
//! binary form spells it as binary. [`encode_acc_value`] performs that mapping on the
//! way out and [`split_bytes`] on the way in — one place each, so no second
//! copy of the rule can drift.
//!
//! Frames on an acc link are unframed variant values: no version byte (the link
//! codec is declared through the environment, like JSON lines), and the variant
//! head carries the payload length so sequential values frame themselves.
//!
//! ## The fallback is not optional
//!
//! A host whose payload type cannot hold bytes (every `Value`-typed host seam)
//! must still get a working frame, so the bytes can always be put back into the
//! JSON mapping where they sat: that is [`FrameBytes::embed`], and it reproduces
//! today's frame field for field. Losing the compactness of one hop is a cost;
//! losing the frame would be a bug.

use acc::Value as Acc;
use base64::Engine as _;
use serde_json::Value;

/// The key an opaque payload rides under in its JSON spelling: an object whose
/// ONLY key is this one holds base64 of the payload's bytes.
pub const ACC_PAYLOAD_KEY: &str = "$acc";

/// The base64 alphabet, spelled once.
const BASE64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

/// The JSON spelling of one opaque payload: `{"$acc": "<base64>"}`.
pub fn acc_payload(bytes: &[u8]) -> Value {
    let mut payload = serde_json::Map::new();
    payload.insert(
        ACC_PAYLOAD_KEY.to_string(),
        Value::String(BASE64.encode(bytes)),
    );
    Value::Object(payload)
}

/// The bytes a value stands for, when it is the JSON spelling: `Some` only for
/// an object whose ONLY key is [`ACC_PAYLOAD_KEY`] and whose value is base64.
/// `None` is "not an opaque payload" — never an error, because that is the
/// majority shape on this wire.
pub fn payload_bytes(data: &Value) -> Option<Vec<u8>> {
    let object = data.as_object()?;
    if object.len() != 1 {
        return None;
    }
    BASE64.decode(object.get(ACC_PAYLOAD_KEY)?.as_str()?).ok()
}

/// One frame's opaque bytes: WHERE they sat and what they were.
///
/// The path is the chain of map keys from the frame's root down to the value
/// the bytes replaced, so a payload nested inside an envelope (gravity's
/// `{"name":…, "island":…, "data": <blob>}`) keeps its position when it is put
/// back. Empty path = the bytes WERE the root value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameBytes {
    /// Map keys from the frame root to the value the bytes occupied, outermost first.
    pub path: Vec<String>,
    /// The payload itself.
    pub bytes: Vec<u8>,
}

impl FrameBytes {
    /// A payload that occupied `path` inside the frame.
    pub fn new(path: Vec<String>, bytes: Vec<u8>) -> Self {
        Self { path, bytes }
    }

    /// The JSON spelling of this payload placed back where the bytes sat —
    /// `false` when the path no longer resolves to a value in `data` (a frame
    /// whose shape changed under us; the caller states that rather than
    /// silently dropping a payload).
    pub fn embed(&self, data: &mut Value) -> bool {
        // The path is absolute, recorded against the whole frame, while callers hand us the
        // payload the path lives IN (`emit`'s `data`), so the leading components — the routing
        // head — are already gone by the time the bytes are put back. Try the path as given
        // first, then each shorter suffix: the first one that resolves is the payload's base.
        for skip in 0..self.path.len() {
            if let Some(cursor) = self.path.get(skip..).and_then(|path| walk(data, path)) {
                *cursor = acc_payload(&self.bytes);
                return true;
            }
        }
        false
    }
}

/// The value at `path`, if every component resolves.
fn walk<'a>(data: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    let mut cursor = data;
    for key in path {
        cursor = cursor.get_mut(key.as_str())?;
    }
    Some(cursor)
}

// ------------------------------------------------------------ the codec --

/// One JSON-shaped value as an acc variant value, with every
/// `{"$acc": "<base64>"}` mapping replaced by a byte cell. Non-negative
/// integers become `Uint`, negative ones `Int` (the exact inverse of [`split_bytes`]);
/// the acc JSON-text boundary's text spelling for wide integers is not used here
/// because this conversion is lossless for every `u64`/`i64`.
fn to_acc_value(value: &Value) -> Result<Acc, String> {
    Ok(match value {
        Value::Null => Acc::Null,
        Value::Bool(b) => Acc::Bool(*b),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                Acc::Uint(u)
            } else if let Some(i) = n.as_i64() {
                Acc::Int(i)
            } else if let Some(f) = n.as_f64() {
                Acc::Float(f)
            } else {
                return Err(format!("number {n} has no acc form"));
            }
        }
        Value::String(s) => Acc::Str(s.clone()),
        Value::Array(items) => Acc::List(
            items
                .iter()
                .map(to_acc_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(map) => {
            if let Some(bytes) = payload_bytes(value) {
                return Ok(Acc::Bytes(bytes));
            }
            let mut pairs = Vec::with_capacity(map.len());
            for (key, item) in map {
                pairs.push((key.clone(), to_acc_value(item)?));
            }
            Acc::Map(pairs)
        }
    })
}

/// One JSON-shaped value as acc variant bytes: `$acc` mappings become native
/// byte cells; no version byte (the link codec is declared, and the variant head
/// is self-delimiting).
pub fn encode_acc_value(value: &Value) -> Result<Vec<u8>, String> {
    let acc = to_acc_value(value)?;
    acc::encode_value_bytes(&acc).map_err(|e| format!("value is not encodable as acc: {e}"))
}

/// One acc variant value as the wire's two halves: the JSON-shaped value and
/// the opaque bytes it carried, if any.
///
/// acc's variant layer maps 1:1 onto `serde_json::Value` (null, bool, int/uint,
/// float, string, arrays, string-keyed ordered maps); the ONE variant with no
/// JSON counterpart is the byte cell, and it is lifted OUT of the tree (leaving
/// `null` where it sat) instead of failing the decode, which is what a
/// `Value`-typed reader does today.
pub fn split_bytes(value: Acc) -> Result<(Value, Option<FrameBytes>), String> {
    let mut lifted: Option<FrameBytes> = None;
    let mut path: Vec<String> = Vec::new();
    let value = to_json(value, &mut path, &mut lifted)?;
    Ok((value, lifted))
}

fn to_json(
    value: Acc,
    path: &mut Vec<String>,
    lifted: &mut Option<FrameBytes>,
) -> Result<Value, String> {
    Ok(match value {
        Acc::Null => Value::Null,
        Acc::Bool(b) => Value::Bool(b),
        Acc::Uint(u) => Value::from(u),
        Acc::Int(i) => Value::from(i),
        Acc::Float(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .ok_or_else(|| format!("float {f} has no JSON form"))?,
        Acc::Str(s) => Value::String(s),
        Acc::Bytes(bytes) => {
            if lifted.is_some() {
                return Err("one frame may carry at most one byte payload".to_string());
            }
            *lifted = Some(FrameBytes::new(path.clone(), bytes));
            // The hole the payload leaves: `null`, so the JSON shape stays
            // walkable (a host that reads the path still finds a value there).
            Value::Null
        }
        Acc::List(items) => Value::Array(
            items
                .into_iter()
                .map(|item| to_json(item, path, lifted))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Acc::Map(pairs) => {
            let mut object = serde_json::Map::new();
            for (key, item) in pairs {
                path.push(key.clone());
                let item = to_json(item, path, lifted);
                path.pop();
                object.insert(key, item?);
            }
            Value::Object(object)
        }
    })
}

/// One acc variant value from `bytes`, exactly: trailing bytes are refused.
pub fn decode_acc_value(bytes: &[u8]) -> Result<(Value, Option<FrameBytes>), String> {
    let mut reader = acc::Reader::new(bytes);
    let value = <Acc as acc::Decode>::decode(&mut reader)
        .map_err(|e| format!("malformed acc value: {e}"))?;
    if reader.remaining() != 0 {
        return Err("trailing bytes after acc value".to_string());
    }
    split_bytes(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The mapping round-trips: bytes → JSON spelling → bytes.
    #[test]
    fn the_json_spelling_round_trips() {
        let bytes = vec![0u8, 1, 2, 254, 255];
        let spelled = acc_payload(&bytes);
        assert_eq!(spelled, json!({ "$acc": "AAEC/v8=" }));
        assert_eq!(payload_bytes(&spelled), Some(bytes));
    }

    /// Only the exact shape is a payload: the marker beside a sibling key, or a
    /// non-base64 value, is ordinary data.
    #[test]
    fn only_the_exact_shape_is_a_payload() {
        assert_eq!(payload_bytes(&json!({ "$acc": "AA==", "x": 1 })), None);
        assert_eq!(payload_bytes(&json!({ "$acc": "not base64!" })), None);
        assert_eq!(payload_bytes(&json!([1, 2, 3])), None);
        assert_eq!(payload_bytes(&json!("AA==")), None);
    }

    /// A frame that carries the mapping writes a REAL BYTE cell at the same position —
    /// no base64 on the acc wire — and the read half lifts it back out at its path.
    #[test]
    fn an_acc_frame_carries_the_bytes_not_the_base64() {
        let content = vec![0x01u8, 0x61, 0x78, 0x01];
        let frame = json!({
            "host": { "type": "emit", "args": {
                "event": "ui:turn.done",
                "data": { "name": "ui:turn.done", "island": "i", "data": acc_payload(&content) },
            }},
        });
        let wire = encode_acc_value(&frame).expect("encodes");
        let base64 = acc_payload(&content)[ACC_PAYLOAD_KEY]
            .as_str()
            .expect("base64 text")
            .as_bytes()
            .to_vec();
        assert!(
            !wire.windows(base64.len()).any(|w| w == base64.as_slice()),
            "the wire must carry bytes, not the base64 spelling"
        );

        let (value, lifted) = decode_acc_value(&wire).expect("decodes");
        let lifted = lifted.expect("the frame carried bytes");
        assert_eq!(lifted.bytes, content);
        assert_eq!(lifted.path, vec!["host", "args", "data", "data"]);
        assert_eq!(value["host"]["args"]["data"]["data"], Value::Null);
        assert_eq!(value["host"]["args"]["event"], "ui:turn.done");
    }

    /// The fallback reproduces the JSON-path frame exactly: bytes put back as
    /// the base64 mapping where they sat.
    #[test]
    fn embedding_the_bytes_reproduces_the_json_frame() {
        let content = vec![9u8, 8, 7];
        let original = json!({ "name": "e", "data": acc_payload(&content) });
        let wrapped = json!({ "wrapped": original });
        let wire = encode_acc_value(&wrapped).expect("encodes");
        let (value, lifted) = decode_acc_value(&wire).expect("decodes");
        let lifted = lifted.expect("bytes");
        let mut data = value;
        assert!(lifted.embed(&mut data));
        assert_eq!(data, wrapped);
    }

    /// Every frame that existed before bytes existed converts 1:1 — the
    /// regression that matters.
    #[test]
    fn a_frame_without_bytes_maps_one_to_one() {
        let frame = json!({
            "id": 7,
            "kind": "call",
            "event": "e",
            "args": { "a": [1, 2.5, true, null, "t"], "b": { "c": -3 } },
        });
        let wire = encode_acc_value(&frame).expect("encodes");
        let (back, lifted) = decode_acc_value(&wire).expect("decodes");
        assert!(lifted.is_none());
        assert_eq!(back, frame);
    }
}
