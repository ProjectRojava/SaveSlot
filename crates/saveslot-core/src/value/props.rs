//! Property tests: parsers never panic, and every value survives text → parse → text.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use chrono::{FixedOffset, NaiveDate, NaiveTime, TimeZone as _};
use proptest::prelude::*;
use rust_decimal::Decimal;

use super::{
    ArrayItem, ArrayView, Inet, Interval, RangeView, Scalar, TypeCategory, Value, canonical_text,
    parse,
};
use crate::EngineKind;

fn categories() -> Vec<TypeCategory> {
    Scalar::ALL
        .iter()
        .flat_map(|s| {
            [
                TypeCategory::Scalar(*s),
                TypeCategory::Array(*s),
                TypeCategory::Range(*s),
            ]
        })
        .collect()
}

fn round_trips(value: &Value<'_>, cat: TypeCategory, engine: EngineKind) {
    let text = canonical_text(value, cat.scalar(), engine);
    let back = parse(cat, &text);
    assert_eq!(
        canonical_text(&back, cat.scalar(), engine),
        text,
        "{value:?}"
    );
    assert!(!matches!(back, Value::Other(_)), "{text} did not parse");
}

fn date() -> impl Strategy<Value = NaiveDate> {
    // PostgreSQL's range is 4713 BC to 5874897 AD; chrono stops at 262143.
    (-4712i32..=262_142, 1u32..=12, 1u32..=31)
        .prop_filter_map("valid date", |(y, m, d)| NaiveDate::from_ymd_opt(y, m, d))
}

fn time() -> impl Strategy<Value = NaiveTime> {
    (0u32..24, 0u32..60, 0u32..60, 0u32..1_000_000)
        .prop_filter_map("valid time", |(h, m, s, us)| {
            NaiveTime::from_hms_micro_opt(h, m, s, us)
        })
}

fn offset() -> impl Strategy<Value = FixedOffset> {
    (-15 * 3600i32..=15 * 3600).prop_filter_map("offset", FixedOffset::east_opt)
}

fn item_text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[{},\"\\\\ a-z]{0,6}".prop_map(|s| s),
        Just("NULL".to_owned()),
        Just("null".to_owned()),
    ]
}

fn items(depth: u32) -> BoxedStrategy<Vec<ArrayItem<'static>>> {
    let leaf = prop_oneof![
        Just(ArrayItem::Null),
        item_text().prop_map(|t| ArrayItem::Text(Cow::Owned(t))),
    ];
    if depth == 0 {
        prop::collection::vec(leaf, 0..5).boxed()
    } else {
        prop_oneof![
            prop::collection::vec(leaf, 0..5),
            // Sub-arrays of a multi-dimensional array are never empty.
            prop::collection::vec(
                items(depth - 1).prop_filter("non-empty", |v| !v.is_empty()),
                1..3
            )
            .prop_map(|v| v.into_iter().map(ArrayItem::Nested).collect()),
        ]
        .boxed()
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn parsers_never_panic_on_any_text(text in any::<String>()) {
        for cat in categories() {
            let _ = parse(cat, &text);
        }
    }

    #[test]
    fn parsers_never_panic_on_near_miss_text(text in "[0-9a-fA-F\\\\x:.+ ,\\-{}()\\[\\]\"/eE]{0,40}") {
        for cat in categories() {
            let _ = parse(cat, &text);
        }
    }

    #[test]
    fn floats_round_trip_bit_for_bit(f in any::<f64>(), g in any::<f32>()) {
        for (v, scalar, engine) in [
            (f, Scalar::Float64, EngineKind::Postgres),
            (f64::from(g), Scalar::Float32, EngineKind::Postgres),
            (f, Scalar::Float64, EngineKind::Cockroach),
            (f64::from(g), Scalar::Float32, EngineKind::Cockroach),
        ] {
            let text = canonical_text(&Value::Float(v), scalar, engine);
            let Value::Float(back) = parse(TypeCategory::Scalar(scalar), &text) else {
                panic!("{text} did not parse");
            };
            if scalar == Scalar::Float32 {
                prop_assert!((back as f32).to_bits() == (v as f32).to_bits() || v.is_nan());
            } else {
                prop_assert!(back.to_bits() == v.to_bits() || (v.is_nan() && back.is_nan()));
            }
        }
    }

    #[test]
    fn decimals_round_trip_in_both_engines_styles(m in any::<i64>(), scale in 0u32..=28) {
        let d = Decimal::new(m, scale);
        for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
            let text = canonical_text(&Value::Decimal(d), Scalar::Numeric, engine);
            let back = parse(TypeCategory::Scalar(Scalar::Numeric), &text);
            prop_assert_eq!(&back, &Value::Decimal(d), "{}", text);
            prop_assert_eq!(canonical_text(&back, Scalar::Numeric, engine), text);
        }
    }

    #[test]
    fn dates_times_and_timestamps_round_trip(d in date(), t in time(), off in offset()) {
        let ts = d.and_time(t);
        let tz = off.from_local_datetime(&ts).single().expect("fixed offsets are unambiguous");
        for (v, s) in [
            (Value::Date(d), Scalar::Date),
            (Value::Time(t), Scalar::Time),
            (Value::TimeTz(t, off), Scalar::TimeTz),
            (Value::Timestamp(ts), Scalar::Timestamp),
            (Value::TimestampTz(tz), Scalar::TimestampTz),
        ] {
            round_trips(&v, TypeCategory::Scalar(s), EngineKind::Postgres);
            let text = canonical_text(&v, s, EngineKind::Postgres);
            prop_assert_eq!(parse(TypeCategory::Scalar(s), &text), v);
        }
    }

    #[test]
    fn intervals_round_trip(months in any::<i32>(), days in any::<i32>(), micros in -(1i64 << 50)..(1i64 << 50)) {
        let v = Value::Interval(Interval { months, days, micros });
        round_trips(&v, TypeCategory::Scalar(Scalar::Interval), EngineKind::Postgres);
        let text = canonical_text(&v, Scalar::Interval, EngineKind::Postgres);
        prop_assert_eq!(parse(TypeCategory::Scalar(Scalar::Interval), &text), v);
    }

    #[test]
    fn bytes_uuids_and_addresses_round_trip(b in prop::collection::vec(any::<u8>(), 0..64), u in any::<u128>(), v4 in any::<u32>(), v6 in any::<u128>(), p4 in 0u8..=32, p6 in 0u8..=128) {
        round_trips(&Value::Bytes(Cow::Owned(b)), TypeCategory::Scalar(Scalar::Bytes), EngineKind::Postgres);
        round_trips(&Value::Uuid(uuid::Uuid::from_u128(u)), TypeCategory::Scalar(Scalar::Uuid), EngineKind::Postgres);
        for (addr, prefix) in [(IpAddr::V4(Ipv4Addr::from(v4)), p4), (IpAddr::V6(Ipv6Addr::from(v6)), p6)] {
            for s in [Scalar::Inet, Scalar::Cidr] {
                let v = Value::Inet(Inet { addr, prefix });
                round_trips(&v, TypeCategory::Scalar(s), EngineKind::Postgres);
                let text = canonical_text(&v, s, EngineKind::Postgres);
                prop_assert_eq!(parse(TypeCategory::Scalar(s), &text), v);
            }
        }
    }

    #[test]
    fn arrays_round_trip_any_element_text(items in items(2)) {
        let v = Value::Array(ArrayView { element: Scalar::Text, dimensions: None, items });
        let text = canonical_text(&v, Scalar::Text, EngineKind::Postgres);
        prop_assert_eq!(parse(TypeCategory::Array(Scalar::Text), &text), v);
    }

    #[test]
    fn ranges_round_trip_any_bound_text(lower in prop::option::of(item_text()), upper in prop::option::of(item_text()), li in any::<bool>(), ui in any::<bool>()) {
        let v = Value::Range(RangeView {
            element: Scalar::Text,
            empty: false,
            lower: lower.map(Cow::Owned),
            upper: upper.map(Cow::Owned),
            lower_inclusive: li,
            upper_inclusive: ui,
        });
        let text = canonical_text(&v, Scalar::Text, EngineKind::Postgres);
        prop_assert_eq!(parse(TypeCategory::Range(Scalar::Text), &text), v);
    }
}
