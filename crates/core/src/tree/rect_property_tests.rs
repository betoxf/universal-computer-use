//! Properties of geometry validation, hashing, serde and point containment over
//! generated and adversarial rectangles.

use super::{MAX_GEOMETRY_MAGNITUDE, Rect};
use crate::Point;

const TRIPLES: usize = 640;
const ADVERSARIAL: &[f64] = &[
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    -0.0,
    0.0,
    f64::MAX,
    f64::MIN,
    f64::MIN_POSITIVE,
    f64::EPSILON,
    5e-324,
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

    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn rect(&mut self) -> Rect {
        let mut rect = Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        for field in [&mut rect.x, &mut rect.y, &mut rect.width, &mut rect.height] {
            *field = match self.below(6) {
                0 => 0.0,
                1 => -(self.unit() * 2_000.0),
                2 => (self.unit() * 2.0 - 1.0) * 4_000.0,
                3 => {
                    if self.below(2) == 0 {
                        1.0e6
                    } else {
                        -1.0e6
                    }
                }
                4 => (self.unit() * 8_000.0).round() * 0.125,
                _ => (self.unit() * 3_000.0).round() * 0.01,
            };
        }
        rect
    }

    fn safe_rect(&mut self) -> Rect {
        let rect = self.rect();
        if law_safe(&rect) {
            return rect;
        }
        let (x, y) = (self.unit() * 2.0e6 - 1.0e6, self.unit() * 2.0e6 - 1.0e6);
        Rect {
            x,
            y,
            width: self.unit() * 1_000.0,
            height: self.unit() * 1_000.0,
        }
    }
}

fn law_safe(rect: &Rect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|v| v.is_finite())
        && rect.x.abs() <= 1.0e6
        && rect.y.abs() <= 1.0e6
        && (0.0..=2_500.0).contains(&rect.width)
        && (0.0..=2_500.0).contains(&rect.height)
}

fn intersect(left: &Rect, right: &Rect) -> Rect {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    Rect {
        x,
        y,
        width: (left.x + left.width).min(right.x + right.width) - x,
        height: (left.y + left.height).min(right.y + right.height) - y,
    }
}

fn points(left: &Rect, right: &Rect) -> Vec<Point> {
    let xs = [
        left.x,
        right.x,
        left.x + left.width,
        right.x + right.width,
        (left.x + right.x) / 2.0,
        left.x - 1.0,
        -0.0,
    ];
    let ys = [
        left.y,
        right.y,
        left.y + left.height,
        right.y + right.height,
        left.y + left.height - 0.5,
        -0.0,
    ];
    xs.iter()
        .flat_map(|x| ys.iter().map(|y| Point { x: *x, y: *y }))
        .collect()
}

#[test]
fn intersection_laws_hold_for_every_generated_triple() {
    let mut rng = Rng::new(0x5eed_1234);
    let mut checked = 0_usize;
    for index in 0..TRIPLES {
        let (a, b, c) = (rng.safe_rect(), rng.safe_rect(), rng.safe_rect());
        if !(law_safe(&a) && law_safe(&b) && law_safe(&c)) {
            continue;
        }
        checked += 1;
        let meet = intersect(&a, &b);
        let swapped = intersect(&b, &a);
        let again = intersect(&a, &a);
        let left = intersect(&meet, &c);
        let right = intersect(&a, &intersect(&b, &c));
        let nothing = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        let mut flat = a;
        flat.height = 0.0;
        for point in points(&a, &b) {
            let both = a.contains(&point) && b.contains(&point);
            let all = both && c.contains(&point);
            let inside = [
                meet.contains(&point),
                swapped.contains(&point),
                again.contains(&point),
                left.contains(&point),
                right.contains(&point),
            ];
            let expected = [both, both, a.contains(&point), all, all];
            assert_eq!(inside, expected, "triple {index} at {point:?}");
            assert!(both || !meet.contains(&point), "monotone {index}");
            assert!(!intersect(&a, &nothing).contains(&point), "empty absorbs");
            assert!(!intersect(&a, &flat).contains(&point), "flat absorbs");
        }
        let edges = [
            Point {
                x: a.x + a.width,
                y: a.y,
            },
            Point {
                x: a.x,
                y: a.y + a.height,
            },
        ];
        for edge in edges {
            assert!(!a.contains(&edge), "half-open boundary {edge:?}");
        }
    }
    assert!(checked >= 500, "only {checked} triples reached the laws");
}

#[test]
fn validate_matches_its_documented_bounds_on_any_float() {
    let mut rng = Rng::new(0xfeed_ba5e);
    let mut cases = Vec::new();
    for value in ADVERSARIAL {
        for field in 0..4 {
            let mut rect = Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            };
            match field {
                0 => rect.x = *value,
                1 => rect.y = *value,
                2 => rect.width = *value,
                _ => rect.height = *value,
            }
            cases.push(rect);
        }
    }
    cases.extend((0..400).map(|_| rng.rect()));
    for rect in cases {
        let accepted = rect.x.is_finite()
            && rect.y.is_finite()
            && rect.x.abs() <= MAX_GEOMETRY_MAGNITUDE
            && rect.y.abs() <= MAX_GEOMETRY_MAGNITUDE
            && rect.width.is_finite()
            && rect.height.is_finite()
            && (0.0..=MAX_GEOMETRY_MAGNITUDE).contains(&rect.width)
            && (0.0..=MAX_GEOMETRY_MAGNITUDE).contains(&rect.height);
        let point = Point {
            x: rect.x,
            y: rect.y,
        };
        let _ = rect.contains(&point);
        let result = rect.validate();
        assert_eq!(
            result.is_ok(),
            accepted,
            "{rect:?} validated against bounds"
        );
        if let Ok(valid) = result {
            assert_eq!(valid, rect, "{rect:?} must come back unchanged");
            assert_eq!(valid.validate().ok(), Some(valid), "{rect:?} is not stable");
        }
    }
}

#[test]
fn bounds_hash_is_present_exactly_for_valid_rectangles() {
    let mut rng = Rng::new(0x1234_abcd);
    let mut hashed = 0;
    for _ in 0..600 {
        let rect = if rng.below(2) == 0 {
            rng.rect()
        } else {
            rng.safe_rect()
        };
        let first = rect.bounds_hash();
        assert_eq!(
            first,
            rect.bounds_hash(),
            "{rect:?} hashed twice differently"
        );
        let valid = rect.validate().is_ok();
        assert_eq!(first.is_some(), valid, "{rect:?} hashed without validating");
        let Some(first) = first else {
            continue;
        };
        hashed += 1;
        let copy = Rect { ..rect };
        assert_eq!(
            copy.bounds_hash(),
            Some(first),
            "{rect:?} is not hashed by value"
        );
        let rounded = |value: f64| (value * 100.0).round() / 100.0;
        let quantized = Rect {
            x: rounded(rect.x),
            y: rounded(rect.y),
            width: rounded(rect.width),
            height: rounded(rect.height),
        };
        assert_eq!(
            quantized.bounds_hash(),
            Some(first),
            "{rect:?} changed hash when re-quantised to hundredths"
        );
    }
    assert!(hashed >= 200, "only {hashed} rectangles reached the hasher");
}

#[test]
fn serde_round_trip_keeps_every_finite_field_bit_for_bit() {
    let mut rng = Rng::new(0x0bad_c0de);
    let adversarial = ADVERSARIAL.iter().flat_map(|value| {
        [
            Rect {
                x: *value,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            Rect {
                x: 0.0,
                y: 0.0,
                width: *value,
                height: 1.0,
            },
        ]
    });
    for rect in adversarial.chain((0..400).map(|_| rng.rect())) {
        let text = serde_json::to_string(&rect).expect("every rectangle serialises");
        assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
        let back: Rect = serde_json::from_str(&text).expect("its own output parses");
        let kept = |value: f64| if value.is_finite() { value } else { 0.0 };
        let expected = Rect {
            x: kept(rect.x),
            y: kept(rect.y),
            width: kept(rect.width),
            height: kept(rect.height),
        };
        assert_eq!(back, expected, "{rect:?} changed through {text}");
        for (got, want) in [
            (back.x, expected.x),
            (back.y, expected.y),
            (back.width, expected.width),
            (back.height, expected.height),
        ] {
            assert_eq!(got.to_bits(), want.to_bits(), "{rect:?} through {text}");
        }
    }
}

#[test]
fn missing_and_null_fields_deserialize_to_zero() {
    let zero = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    let cases = [
        ("{}", zero),
        (r#"{"x":null,"y":null}"#, zero),
        (
            r#"{"x":3,"y":-4.5,"width":5,"height":6,"extra":true}"#,
            Rect {
                x: 3.0,
                y: -4.5,
                width: 5.0,
                height: 6.0,
            },
        ),
    ];
    for (text, expected) in cases {
        let rect: Rect = serde_json::from_str(text).expect("payload parses");
        assert_eq!(rect, expected, "{text} did not decode as expected");
    }
    let huge: Rect = serde_json::from_str(r#"{"x":1e308,"y":0,"width":0,"height":0}"#).unwrap();
    assert!(huge.validate().is_err(), "unbounded must not validate");
}
