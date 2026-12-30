//! Conversation affinity: which deployment answered a conversation last, so
//! its next turn goes there and finds the prompt already in the provider's
//! cache. A preference among the deployments that could answer anyway, never a
//! reason to use one that could not.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// How long a turn is remembered, at least: about as long as its prompt may
/// still be cached.
const TTL: Duration = Duration::from_secs(3600);
/// Turns per generation: a few MB each.
const MAX_PINS: usize = 100_000;

/// What tells one conversation from another in a request.
#[derive(Clone, Copy)]
pub struct Conversation<'a> {
    /// The id the client gave it, if any.
    pub session: Option<&'a str>,
    pub body: &'a Map<String, Value>,
}

/// Where a request may have been before. Every id belongs to one key: two
/// keys never share a conversation.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Trail {
    /// What its earlier turns were remembered by, latest first.
    pub before: Vec<u64>,
    /// What to remember this turn by.
    pub now: Option<u64>,
    /// The session, which picks its own deployment when nobody remembers it:
    /// every replica picks the same.
    pub session: Option<u64>,
}

impl Conversation<'_> {
    /// By session id or, without one, by the messages: a request continues the
    /// one whose messages it starts with. A stored response (Responses API)
    /// is always continued where it was made; the rest only with `affinity`.
    pub(super) fn trail(&self, key_id: i64, affinity: bool) -> Trail {
        let mut trail = Trail::default();
        if let Some(id) = self
            .body
            .get("previous_response_id")
            .and_then(Value::as_str)
        {
            trail.before.push(response_id(key_id, id));
        }
        if !affinity {
            return trail;
        }
        if let Some(session) = self.session {
            let id = hash(&(key_id, "session", session));
            trail.before.push(id);
            trail.now = Some(id);
            trail.session = Some(id);
            return trail;
        }
        let mut turns = self.turns(key_id);
        trail.now = turns.pop();
        trail.before.extend(turns.into_iter().rev());
        trail
    }

    /// The conversation up to each of its messages.
    fn turns(&self, key_id: i64) -> Vec<u64> {
        let mut hasher = DefaultHasher::new();
        key_id.hash(&mut hasher);
        for field in ["system", "instructions"] {
            if let Some(value) = self.body.get(field) {
                hash_content(value, &mut hasher);
            }
        }
        match self.body.get("messages").or_else(|| self.body.get("input")) {
            Some(Value::Array(messages)) => messages
                .iter()
                .map(|message| {
                    hash_content(message, &mut hasher);
                    hasher.finish()
                })
                .collect(),
            // The Responses API takes a lone user message as a string: hashed
            // as `{"content": …, "role": "user"}`, a map in key order.
            Some(Value::String(text)) => {
                text.hash(&mut hasher);
                "user".hash(&mut hasher);
                vec![hasher.finish()]
            }
            _ => Vec::new(),
        }
    }
}

/// What a stored response is remembered by.
pub(super) fn response_id(key_id: i64, id: &str) -> u64 {
    hash(&(key_id, "response", id))
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Hashes what was said, not how it was sent: between turns, clients turn
/// strings into text blocks and move `cache_control` from message to message.
fn hash_content(value: &Value, hasher: &mut DefaultHasher) {
    match value {
        Value::String(text) => text.hash(hasher),
        Value::Array(items) => items.iter().for_each(|item| hash_content(item, hasher)),
        Value::Object(fields) => match fields.get("text") {
            Some(text) => hash_content(text, hasher),
            None => fields
                .iter()
                .filter(|(name, _)| !matches!(name.as_str(), "cache_control" | "type"))
                .for_each(|(_, value)| hash_content(value, hasher)),
        },
        other => other.to_string().hash(hasher),
    }
}

/// How much deployment `id` wants a session: the highest score gets it, and
/// each gets sessions in proportion to its weight (rendezvous hashing).
/// Nothing to store, and when a deployment leaves only its sessions move.
pub(super) fn score(session: u64, id: i64, weight: i64) -> f64 {
    let draw = (hash(&(session, id)) as f64 + 0.5) / 2f64.powi(64);
    weight as f64 / -draw.ln()
}

/// The deployment that answered each turn, per model name. Two generations:
/// the old one is dropped whole when the new one fills up or reaches the TTL,
/// so a pin lives for one to two TTLs.
// ponytail: per process, like `HealthMap`; several replicas need a shared store.
pub(super) struct Pins {
    new: HashMap<u64, i64>,
    old: HashMap<u64, i64>,
    since: Instant,
}

impl Default for Pins {
    fn default() -> Self {
        Self {
            new: HashMap::new(),
            old: HashMap::new(),
            since: Instant::now(),
        }
    }
}

impl Pins {
    pub(super) fn get(&mut self, turn: u64, model: &str, now: Instant) -> Option<i64> {
        self.expire(now);
        let slot = hash(&(turn, model));
        self.new.get(&slot).or_else(|| self.old.get(&slot)).copied()
    }

    pub(super) fn set(&mut self, turn: u64, model: &str, deployment: i64, now: Instant) {
        self.expire(now);
        if self.new.len() >= MAX_PINS {
            self.rotate(now);
        }
        self.new.insert(hash(&(turn, model)), deployment);
    }

    fn expire(&mut self, now: Instant) {
        let age = now.saturating_duration_since(self.since);
        if age >= TTL {
            self.rotate(now);
        }
        if age >= 2 * TTL {
            self.old.clear();
        }
    }

    fn rotate(&mut self, now: Instant) {
        self.old = std::mem::take(&mut self.new);
        self.since = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trail(body: Value) -> Trail {
        Conversation {
            session: None,
            body: body.as_object().unwrap(),
        }
        .trail(1, true)
    }

    fn chat(messages: Value) -> Trail {
        trail(json!({ "messages": messages }))
    }

    /// Whether `next` is a later turn of the conversation `first` was in.
    fn continues(next: &Trail, first: &Trail) -> bool {
        first.now.is_some_and(|turn| next.before.contains(&turn))
    }

    #[test]
    fn a_request_continues_the_one_it_starts_with() {
        let system = json!({"role": "system", "content": "Be brief"});
        let hi = json!({"role": "user", "content": "Hi"});
        let hello = json!({"role": "assistant", "content": "Hello"});
        let more = json!({"role": "user", "content": "And now?"});
        let first = chat(json!([system, hi]));
        let second = chat(json!([system, hi, hello, more]));
        assert!(continues(&second, &first));
        assert!(!continues(&first, &second));
        assert!(!continues(&first, &first), "said twice, not continued");
        assert!(!continues(&chat(json!([hi, hello, more])), &first));
        assert!(!continues(&chat(json!([system, more, hello, hi])), &first));

        // The latest turn comes first.
        let third = chat(json!([system, hi, hello, more, hello, hi]));
        let place = |turn: &Trail| third.before.iter().position(|t| Some(*t) == turn.now);
        assert!(place(&second) < place(&first));

        for field in ["system", "instructions"] {
            let with = |text: &str, messages: Value| {
                let mut body = json!({ "messages": messages });
                body[field] = json!(text);
                trail(body)
            };
            let first = with("a", json!([hi]));
            assert!(continues(&with("a", json!([hi, hello, more])), &first));
            assert!(!continues(&with("b", json!([hi, hello, more])), &first));
        }
    }

    #[test]
    fn a_message_is_the_same_however_it_is_sent() {
        let more = json!({"role": "user", "content": "And now?"});
        let first = chat(json!([{"role": "user", "content": [
            {"type": "text", "text": "Hi", "cache_control": {"type": "ephemeral"}}]}]));
        for content in [json!("Hi"), json!([{"type": "input_text", "text": "Hi"}])] {
            let hi = json!({"type": "message", "role": "user", "content": content});
            assert!(continues(&trail(json!({"input": [hi, more]})), &first));
        }
        assert_eq!(trail(json!({"input": "Hi"})), first);

        let image = |url: &str| {
            chat(json!([{"role": "user", "content": [
                {"type": "text", "text": "Hi"},
                {"type": "image_url", "image_url": {"url": url}}]}]))
        };
        assert_ne!(image("a"), image("b"));
    }

    #[test]
    fn a_request_without_messages_leaves_no_trail() {
        for body in [
            json!({"prompt": "Hi"}),
            json!({"messages": []}),
            json!({"messages": 1}),
        ] {
            assert_eq!(trail(body), Trail::default());
        }
        // Nonsense is the provider's to refuse.
        assert!(chat(json!([1, null, "x"])).now.is_some());
    }

    #[test]
    fn a_session_id_wins_and_belongs_to_its_key() {
        let with = |body: Value, key: i64| {
            Conversation {
                session: Some("s"),
                body: body.as_object().unwrap(),
            }
            .trail(key, true)
        };
        let one = with(json!({"input": "a"}), 1);
        assert_eq!(one.before, [one.now.unwrap()]);
        assert_eq!(one, with(json!({"input": "b"}), 1));
        assert_ne!(one, with(json!({"input": "a"}), 2));
    }

    #[test]
    fn a_stored_response_is_followed_without_affinity() {
        let body = json!({"input": "Hi", "previous_response_id": "resp_1"});
        let conversation = Conversation {
            session: Some("s"),
            body: body.as_object().unwrap(),
        };
        let off = conversation.trail(1, false);
        assert_eq!(off.before, [response_id(1, "resp_1")]);
        assert_eq!((off.now, off.session), (None, None));
        // The response is the surer sign of the two.
        assert_eq!(conversation.trail(1, true).before[0], off.before[0]);
    }

    #[test]
    fn sessions_are_shared_by_weight() {
        let best = |session: u64, weights: &[(i64, i64)]| {
            weights
                .iter()
                .max_by(|a, b| score(session, a.0, a.1).total_cmp(&score(session, b.0, b.1)))
                .unwrap()
                .0
        };
        let all = [(1, 1), (2, 3)];
        let first = (0..10_000).filter(|s| best(*s, &all) == 1).count();
        assert!((2_200..2_800).contains(&first), "{first} of 10000");
        // One more deployment takes sessions; it moves none between the rest.
        for session in 0..1_000 {
            let now = best(session, &[(1, 1), (2, 3), (3, 2)]);
            assert!(now == 3 || now == best(session, &all));
        }
    }

    #[test]
    fn pins_are_per_model_and_last_at_least_an_hour() {
        let start = Instant::now();
        let mut pins = Pins::default();
        pins.set(1, "gpt", 7, start);
        assert_eq!(pins.get(1, "gpt", start), Some(7));
        assert_eq!(pins.get(1, "claude", start), None);

        // Kept alive by its turns, forgotten once silent.
        pins.set(1, "gpt", 8, start + TTL / 2);
        assert_eq!(pins.get(1, "gpt", start + TTL * 3 / 2), Some(8));
        assert_eq!(pins.get(1, "gpt", start + TTL * 4), None);

        pins.set(2, "gpt", 9, start + TTL * 4);
        assert_eq!(pins.get(2, "gpt", start + TTL * 7), None, "a long silence");
    }

    #[test]
    fn pins_do_not_grow_without_end() {
        let now = Instant::now();
        let mut pins = Pins::default();
        for n in 0..(MAX_PINS as u64 * 3) {
            pins.set(n, "gpt", 1, now);
        }
        assert!(pins.new.len() + pins.old.len() <= 2 * MAX_PINS);
        assert_eq!(pins.get(MAX_PINS as u64 * 3 - 1, "gpt", now), Some(1));
    }
}
