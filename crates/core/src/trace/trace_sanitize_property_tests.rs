//! Properties of trace redaction over generated nested values: idempotence, no
//! sensitive canary left anywhere, and untouched leaves kept at their path.

use super::sanitize_trace_value;
use serde_json::{Value, json};

const TREES: usize = 400;

/// Keys that name a secret in snake_case, camelCase, PascalCase and acronym runs.
const SENSITIVE_KEYS: &[&str] = &[
    "api_key",
    "APIKey",
    "apiKey",
    "API_TOKEN",
    "AuthSecret",
    "passwordHash",
    "PasswordHash",
    "bearerToken",
    "cookie",
    "cookieHeader",
    "authorization",
    "Authorization",
    "X-Api-Key",
    "privateKey",
    "credentials",
    "jwt",
    "passwd",
    "secret",
    "accessToken",
    "Token",
];

/// Keys no redaction rule may touch.
const SAFE_KEYS: &[&str] = &[
    "alpha",
    "beta",
    "gamma",
    "count",
    "enabled",
    "flags",
    "nodes",
    "region",
    "index",
    "kind",
    "mode",
    "level",
    "phase",
    "zoom",
    "depth",
    "width",
    "height",
    "color",
    "shape",
    "score",
    "speed",
    "rank",
    "cursor",
    "alpha_node",
    "BetaGamma",
];

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        self.0 = state;
        state
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

#[derive(Clone, PartialEq)]
enum Segment {
    Key(String),
    Index(usize),
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key(key) => write!(formatter, ".{key}"),
            Self::Index(index) => write!(formatter, "[{index}]"),
        }
    }
}

struct Sample {
    value: Value,
    canaries: Vec<String>,
    probes: Vec<(Vec<Segment>, String)>,
    nulls: Vec<Vec<Segment>>,
}

struct Builder<'a> {
    rng: &'a mut Rng,
    sequence: usize,
    canaries: Vec<String>,
    probes: Vec<(Vec<Segment>, String)>,
    nulls: Vec<Vec<Segment>>,
}

impl Builder<'_> {
    fn canary(&mut self) -> String {
        self.sequence += 1;
        let canary = format!("CANARY{:04}{:016x}", self.sequence, self.rng.next_u64());
        self.canaries.push(canary.clone());
        canary
    }

    fn probe(&mut self, path: &[Segment]) -> Value {
        self.sequence += 1;
        let probe = format!("PROBE{:04}{:016x}", self.sequence, self.rng.next_u64());
        self.probes.push((path.to_vec(), probe.clone()));
        Value::String(probe)
    }

    fn sensitive(&mut self) -> Value {
        let canary = self.canary();
        match self.rng.below(4) {
            0 => Value::String(canary),
            1 => json!({ "leak": canary, "n": 1 }),
            2 => json!([canary.clone(), { "deeper": canary }]),
            _ => Value::Null,
        }
    }

    fn value(&mut self, depth: usize, path: &mut Vec<Segment>) -> Value {
        let choice = self.rng.below(if depth == 0 { 4 } else { 8 });
        match choice {
            0 | 6 => self.probe(path),
            1 => Value::from(self.rng.below(10_000) as i64),
            2 => Value::Bool(self.rng.below(2) == 0),
            3 => Value::Null,
            4 | 5 => self.object(depth, path),
            _ => self.array(depth, path),
        }
    }

    fn object(&mut self, depth: usize, path: &mut Vec<Segment>) -> Value {
        let entries = 2 + self.rng.below(3);
        let mut map = serde_json::Map::new();
        for _ in 0..entries {
            if self.rng.below(2) == 0 {
                let key = self.rng.pick(SENSITIVE_KEYS).to_string();
                if map.contains_key(&key) {
                    continue;
                }
                let value = self.sensitive();
                if value.is_null() {
                    path.push(Segment::Key(key.clone()));
                    self.nulls.push(path.clone());
                    path.pop();
                }
                map.insert(key, value);
                continue;
            }
            let key = self.rng.pick(SAFE_KEYS).to_string();
            if map.contains_key(&key) {
                continue;
            }
            path.push(Segment::Key(key.clone()));
            let value = self.value(depth - 1, path);
            path.pop();
            map.insert(key, value);
        }
        Value::Object(map)
    }

    fn array(&mut self, depth: usize, path: &mut Vec<Segment>) -> Value {
        let items = self.rng.below(4);
        let mut values = Vec::with_capacity(items);
        for index in 0..items {
            path.push(Segment::Index(index));
            values.push(self.value(depth - 1, path));
            path.pop();
        }
        Value::Array(values)
    }
}

fn sample(seed: u64) -> Sample {
    let mut rng = Rng::new(seed);
    let mut builder = Builder {
        rng: &mut rng,
        sequence: 0,
        canaries: Vec::new(),
        probes: Vec::new(),
        nulls: Vec::new(),
    };
    let mut path = Vec::new();
    let mut root = serde_json::Map::new();
    let denied = builder.rng.pick(SENSITIVE_KEYS).to_string();
    root.insert(denied.clone(), builder.sensitive());
    let kept = builder.rng.pick(SAFE_KEYS).to_string();
    path.push(Segment::Key(kept.clone()));
    root.insert(kept.clone(), builder.probe(&path));
    path.pop();
    let nested = builder.rng.pick(SAFE_KEYS).to_string();
    if nested != kept && nested != denied {
        path.push(Segment::Key(nested.clone()));
        let child = builder.value(2 + (seed as usize % 4), &mut path);
        path.pop();
        root.insert(nested, child);
    }
    let value = Value::Object(root);
    Sample {
        value,
        canaries: builder.canaries,
        probes: builder.probes,
        nulls: builder.nulls,
    }
}

fn at<'a>(mut value: &'a Value, path: &[Segment]) -> Option<&'a Value> {
    for segment in path {
        value = match segment {
            Segment::Key(key) => value.get(key.as_str())?,
            Segment::Index(index) => value.get(*index)?,
        };
    }
    Some(value)
}

#[test]
fn redaction_is_idempotent_and_hides_every_canary() {
    let mut canaries = 0;
    for index in 0..TREES {
        let sample = sample(index as u64 + 1);
        let once = sanitize_trace_value(sample.value.clone());
        let twice = sanitize_trace_value(once.clone());
        assert_eq!(once, twice, "tree {index} is not idempotent");
        let serialized = serde_json::to_string(&once).expect("sanitized tree serializes");
        for canary in &sample.canaries {
            assert!(
                !serialized.contains(canary.as_str()),
                "tree {index} leaked a canary under {}",
                sample
                    .probes
                    .iter()
                    .map(|(path, _)| format!("{path:?}"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
        }
        canaries += sample.canaries.len();
    }
    assert!(canaries >= 300, "only {canaries} canaries were generated");
}

#[test]
fn untouched_leaves_survive_at_their_own_path() {
    let mut probes = 0;
    for index in 0..TREES {
        let sample = sample(index as u64 + 1);
        let sanitized = sanitize_trace_value(sample.value.clone());
        for (path, probe) in &sample.probes {
            assert_eq!(
                at(&sanitized, path),
                Some(&Value::String(probe.clone())),
                "tree {index} lost the non-sensitive leaf at {path:?}"
            );
        }
        for path in &sample.nulls {
            assert_eq!(
                at(&sanitized, path),
                Some(&Value::Null),
                "tree {index} turned a null secret into a body at {path:?}"
            );
        }
        probes += sample.probes.len();
    }
    assert!(probes >= 300, "only {probes} probes were generated");
}

#[test]
fn a_sensitive_key_replaces_its_whole_subtree() {
    for index in 0..TREES {
        let sample = sample(index as u64 + 1);
        let sanitized = sanitize_trace_value(sample.value);
        for canary in &sample.canaries {
            let found = gather_strings(&sanitized)
                .into_iter()
                .any(|text| text.contains(canary.as_str()));
            assert!(!found, "tree {index} kept the secret subtree for {canary}");
        }
    }
}

#[test]
fn scalar_leaves_keep_their_type_and_value() {
    let cases = [
        json!({ "count": 41, "enabled": true, "alpha": null, "level": -7 }),
        json!({ "count": [1, 2, 3], "enabled": { "rank": false } }),
        json!([{ "count": 1.5 }, { "enabled": null }]),
    ];
    for case in cases {
        let sanitized = sanitize_trace_value(case.clone());
        assert_eq!(
            sanitized, case,
            "a value with no secret key must not change"
        );
    }
}

fn gather_strings(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_strings(value, &mut out);
    out
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(map) => map.values().for_each(|entry| collect_strings(entry, out)),
        _ => {}
    }
}
