//! Content-addressed copies of the last complete /api/sessions reply.
use crate::api::ApiSessions;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Default)]
pub(crate) struct Board {
    pub id: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Part {
    Text(String),
    Copy([usize; 2]),
}

#[derive(Deserialize)]
struct Frame {
    changes: u32,
    base: String,
    id: String,
    size: usize,
    parts: Vec<Part>,
    v: u64,
}

impl Board {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { id: format!("{:x}", Sha256::digest(&bytes)), bytes: bytes.into() }
    }

    pub fn apply(&self, data: &str) -> Option<(Self, ApiSessions)> {
        let f: Frame = serde_json::from_str(data).ok()?;
        if f.changes != 1 || f.size > 64 * 1024 * 1024 || (!f.base.is_empty() && f.base != self.id) {
            return None;
        }
        let mut bytes = Vec::new();
        for part in f.parts {
            let slice = match &part {
                Part::Text(text) => text.as_bytes(),
                Part::Copy([start, len]) if !f.base.is_empty() && *len > 0 => {
                    self.bytes.get(*start..start.checked_add(*len)?)?
                }
                _ => return None,
            };
            if slice.is_empty() || slice.len() > f.size - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(slice);
        }
        if bytes.len() != f.size {
            return None;
        }
        let next = Self::new(bytes);
        if next.id != f.id {
            return None;
        }
        // The usual decoder tolerates a bad row. A change must never silently lose one.
        #[derive(Deserialize)]
        struct Shape {
            machines: Vec<Rows>,
        }
        #[derive(Deserialize)]
        struct Rows {
            sessions: Vec<serde::de::IgnoredAny>,
        }
        let shape: Shape = serde_json::from_slice(&next.bytes).ok()?;
        let api: ApiSessions = serde_json::from_slice(&next.bytes).ok()?;
        if api.v != Some(f.v)
            || shape.machines.len() != api.machines.len()
            || shape.machines.iter().zip(&api.machines).any(|(a, b)| a.sessions.len() != b.sessions.len())
        {
            return None;
        }
        Some((next, api))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_examples_decode_without_losing_rows() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../../server/board-replies.json")).unwrap();
        let mut prior = Board::default();
        for example in spec["examples"].as_array().unwrap() {
            if example.get("parts").is_some() {
                prior = prior.apply(&example.to_string()).unwrap().0;
            } else if let Some(machines) = example["machines"].as_array() {
                let api: ApiSessions = serde_json::from_value(example.clone()).unwrap();
                assert_eq!(api.machines.len(), machines.len());
                for (raw, machine) in machines.iter().zip(&api.machines) {
                    assert_eq!(machine.sessions.len(), raw["sessions"].as_array().unwrap().len());
                }
            }
        }
        assert!(!prior.id.is_empty());
    }

    #[test]
    fn exact_base_and_complete_result() {
        let first = Board::new(br#"{"machines":[],"v":1}"#.to_vec());
        let last = Board::new(br#"{"machines":[],"v":3}"#.to_vec());
        let mut frame = serde_json::json!({"changes":1,"base":first.id,"id":last.id,"size":last.bytes.len(),
            "v":3,"parts":[[0,first.bytes.len()-2],"3}"]});
        let next = first.apply(&frame.to_string()).unwrap().0;
        assert_eq!(next.bytes, last.bytes);
        assert!(next.apply(&frame.to_string()).is_none());
        frame["parts"][1] = "4}".into();
        assert!(first.apply(&frame.to_string()).is_none());
        frame["parts"][0] = serde_json::json!([usize::MAX, 1]);
        assert!(first.apply(&frame.to_string()).is_none());
        frame["base"] = "".into();
        frame["parts"] = serde_json::json!([std::str::from_utf8(&last.bytes).unwrap()]);
        assert!(Board::default().apply(&frame.to_string()).is_some());
        frame["changes"] = 2.into();
        assert!(first.apply(&frame.to_string()).is_none());
    }
}
