//! Checks `canvas_core::yaml` against fixtures that real Ruby (Psych 5.3)
//! produced (`fixtures/generate_yaml.rb`). `rust_yaml.json` goes the other way:
//! Rust writes it and `fixtures/check_yaml.rb` has Ruby load it back.

use std::path::PathBuf;

use canvas_core::yaml::{self, Date, Time, Value};
use serde_json::{Value as Json, json};

fn fixture(name: &str) -> Json {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The same description `generate_yaml.rb#describe_yaml` produces in Ruby.
fn describe(v: &Value) -> Json {
    match v {
        Value::Nil => json!(["nil"]),
        Value::Bool(b) => json!(["bool", b]),
        Value::Int(n) => json!(["int", n.to_string()]),
        Value::BigInt(n) => json!(["int", n.to_string()]),
        Value::Float(x) => {
            if x.is_nan() {
                json!(["float", "nan"])
            } else if x.is_infinite() {
                json!(["float", if x.is_sign_positive() { "inf" } else { "-inf" }])
            } else if *x == 0.0 {
                json!(["float", if x.is_sign_negative() { "-0.0" } else { "0.0" }])
            } else {
                // Compare float formatting via Psych/Ruby's Float#to_s
                let encoded = yaml::encode(&Value::Float(*x));
                let s = encoded.trim_start_matches("--- ").trim_end_matches('\n');
                json!(["float", s])
            }
        }
        Value::BigDecimal(s) => json!(["bigdecimal", s]),
        Value::Symbol(s) => json!(["sym", s]),
        Value::Str(s) => json!(["str", s]),
        Value::Binary(b) => json!(["binary", hex(b)]),
        Value::Date(d) => json!(["date", d.year, d.month, d.day]),
        Value::Time(t) => json!([
            "time",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.min,
            t.sec,
            t.nsec,
            t.utc,
            t.utc_offset
        ]),
        Value::DateTime(t) => json!([
            "datetime",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.min,
            t.sec,
            t.nsec,
            t.utc,
            t.utc_offset
        ]),
        Value::Array(items) => json!(["array", items.iter().map(describe).collect::<Vec<_>>()]),
        Value::Hash(entries) => json!([
            "hash",
            entries
                .iter()
                .map(|(k, v)| json!([describe(k), describe(v)]))
                .collect::<Vec<_>>()
        ]),
        Value::HashWithIndifferentAccess(entries) => json!([
            "hwia",
            entries
                .iter()
                .map(|(k, v)| json!([describe(k), describe(v)]))
                .collect::<Vec<_>>()
        ]),
        Value::Object { class, .. } if matches!(class.as_str(), "Class" | "StandardError") => json!(["object", class, []]),
        Value::Object { class, ivars } => json!([
            "object",
            class,
            ivars
                .iter()
                .map(|(k, v)| json!([describe(k), describe(v)]))
                .collect::<Vec<_>>()
        ]),
    }
}

#[test]
fn ruby_yaml_decodes_to_described_value_and_reencodes_identically() {
    let fixtures = fixture("yaml.json");
    let list = fixtures.as_array().unwrap();
    let mut failures = Vec::new();
    for f in list {
        let name = f["name"].as_str().unwrap();
        let src = f["yaml"].as_str().unwrap();
        match yaml::decode(src) {
            Err(e) => failures.push(format!("{name}: decode error: {e:?}")),
            Ok(v) => {
                let got_desc = describe(&v);
                if got_desc != f["value"] {
                    failures.push(format!(
                        "{name}: value mismatch\n  expected: {}\n  got:      {}",
                        f["value"], got_desc
                    ));
                    continue;
                }
                let reencoded = yaml::encode(&v);
                if reencoded != src {
                    failures.push(format!(
                        "{name}: byte mismatch\n  expected: {src:?}\n  got:      {reencoded:?}"
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} fixtures failed:\n{}",
        failures.len(),
        list.len(),
        failures.join("\n")
    );
    assert!(list.len() >= 100);
}

#[test]
fn errors_say_whether_rails_raises_too() {
    assert_eq!(yaml::decode(""), Ok(Value::Nil));
    assert_eq!(yaml::decode("   \n"), Ok(Value::Nil));
    let e = yaml::decode("--- !ruby/regexp /abc/\n").unwrap_err();
    assert_eq!(e.ruby_class(), "Psych::DisallowedClass");
    assert_eq!(e.ruby_message(), "Tried to load unspecified class: Regexp");
    assert_eq!(yaml::decode("--- 1\n...\nextra\n"), Ok(Value::Int(1)));
    assert_eq!(yaml::decode("--- \"unterminated\n").unwrap_err().ruby_class(), "Psych::SyntaxError");
}

#[test]
fn bigdecimal_and_helpers_work() {
    assert_eq!(yaml::parse_bigdecimal("9:0.9e0").unwrap(), 0.9);
    assert_eq!(yaml::parse_bigdecimal("9:0.0").unwrap(), 0.0);
    assert_eq!(yaml::parse_bigdecimal("18:-0.12345e2").unwrap(), -12.345);
    assert_eq!(yaml::parse_bigdecimal("9:0.625e0").unwrap(), 0.625);
    assert!(yaml::parse_bigdecimal("bad").is_err());

    let h = yaml::decode("---\n:enabled: true\nname: Canvas\n").unwrap();
    assert_eq!(h.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(h.get("name").and_then(Value::as_str), Some("Canvas"));
    assert_eq!(h.get("missing"), None);
}

/// Rust-encoded YAML values for `fixtures/check_yaml.rb` to load back in Ruby.
#[test]
fn rust_yaml_fixture_is_current() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/rust_yaml.json");
    let expected = rust_made();
    let text = serde_json::to_string_pretty(&expected).unwrap() + "\n";
    if std::env::var_os("UPDATE_RUST_FIXTURES").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        text,
        "run with UPDATE_RUST_FIXTURES=1"
    );
}

fn rust_made() -> Json {
    let cases: Vec<(&str, Value)> = vec![
        (
            "rust_account_settings",
            Value::Hash(vec![
                (
                    Value::Symbol("restrict_student_past_view".into()),
                    Value::Hash(vec![
                        (Value::Symbol("value".into()), Value::Bool(true)),
                        (Value::Symbol("locked".into()), Value::Bool(false)),
                    ]),
                ),
                (
                    Value::Symbol("label".into()),
                    Value::Str("Zoë ✓ 日本語 🎉".into()),
                ),
                (
                    Value::Symbol("multiline".into()),
                    Value::Str("Line 1\nLine 2\n".into()),
                ),
                (
                    Value::Symbol("tricky".into()),
                    Value::Array(vec![
                        Value::Str("yes".into()),
                        Value::Str("Y".into()),
                        Value::Str("123".into()),
                        Value::Str("08".into()),
                        Value::Str("<<".into()),
                        Value::Str("".into()),
                        Value::Str(" ".into()),
                        Value::Nil,
                    ]),
                ),
                (Value::Symbol("empty_h".into()), Value::Hash(vec![])),
                (Value::Symbol("empty_a".into()), Value::Array(vec![])),
            ]),
        ),
        (
            "rust_grading_standard_points",
            Value::Array(vec![
                Value::Array(vec![
                    Value::Str("A".into()),
                    Value::BigDecimal("9:0.9e0".into()),
                ]),
                Value::Array(vec![
                    Value::Str("B+".into()),
                    Value::BigDecimal("9:0.8e0".into()),
                ]),
                Value::Array(vec![
                    Value::Str("F".into()),
                    Value::BigDecimal("9:0.0".into()),
                ]),
            ]),
        ),
        (
            "rust_hwia",
            Value::HashWithIndifferentAccess(vec![
                (Value::Str("course_id".into()), Value::Int(42)),
                (Value::Str("weight".into()), Value::Float(0.75)),
                (
                    Value::Str("due_on".into()),
                    Value::Date(Date {
                        year: 2025,
                        month: 9,
                        day: 1,
                    }),
                ),
                (
                    Value::Str("updated_at".into()),
                    Value::Time(Time {
                        year: 2025,
                        month: 9,
                        day: 1,
                        hour: 14,
                        min: 30,
                        sec: 0,
                        nsec: 500_000_000,
                        utc: true,
                        utc_offset: 0,
                    }),
                ),
            ]),
        ),
        (
            "rust_time_with_zone",
            Value::Object {
                class: "ActiveSupport::TimeWithZone".into(),
                ivars: vec![
                    (
                        Value::Str("utc".into()),
                        Value::Time(Time {
                            year: 2025,
                            month: 6,
                            day: 15,
                            hour: 16,
                            min: 20,
                            sec: 30,
                            nsec: 0,
                            utc: true,
                            utc_offset: 0,
                        }),
                    ),
                    (
                        Value::Str("zone".into()),
                        Value::Object {
                            class: "ActiveSupport::TimeZone".into(),
                            ivars: vec![(
                                Value::Str("name".into()),
                                Value::Str("America/Denver".into()),
                            )],
                        },
                    ),
                    (
                        Value::Str("time".into()),
                        Value::Time(Time {
                            year: 2025,
                            month: 6,
                            day: 15,
                            hour: 10,
                            min: 20,
                            sec: 30,
                            nsec: 0,
                            utc: true,
                            utc_offset: 0,
                        }),
                    ),
                ],
            },
        ),
        (
            "rust_binary",
            Value::Binary(vec![0x80, 0x81, 0xFE, 0xFF]),
        ),
        (
            "rust_symbols_and_floats",
            Value::Hash(vec![
                (Value::Symbol("".into()), Value::Float(f64::INFINITY)),
                (Value::Symbol("neg_inf".into()), Value::Float(f64::NEG_INFINITY)),
                (Value::Symbol("nan".into()), Value::Float(f64::NAN)),
                (Value::Symbol("neg_zero".into()), Value::Float(-0.0)),
                (Value::Symbol("sci".into()), Value::Float(1.5e-10)),
            ]),
        ),
    ];

    let out: Vec<Json> = cases
        .into_iter()
        .map(|(name, v)| {
            let encoded = yaml::encode(&v);
            // Also verify Rust can round-trip its own output
            let decoded = yaml::decode(&encoded).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(describe(&decoded), describe(&v), "{name}: rust self round-trip");
            json!({
                "name": name,
                "yaml": encoded,
                "value": describe(&v),
            })
        })
        .collect();

    json!(out)
}

/// `fixtures/psych_diff.json` (`fixtures/psych_diff.rb`): real rows from the
/// slot DBs plus edge cases, as Canvas's Psych loads them. Rust must decode
/// what Psych decodes to the same value, re-dump it the way Psych does, and
/// fail with the same Ruby exception class where Psych raises.
#[test]
fn decodes_and_fails_like_canvas_psych() {
    let fixtures = fixture("psych_diff.json");
    let list = fixtures.as_array().unwrap();
    let mut failures = Vec::new();
    for f in list {
        let name = f["source"].as_str().unwrap();
        let src = f["yaml"].as_str().unwrap();
        let got = yaml::decode(src);
        match (&f["error"], got) {
            (Json::String(class), Ok(v)) => failures.push(format!(
                "{name}: Rails raised {class}, Rust decoded {}\n  {src:?}",
                describe(&v)
            )),
            (Json::String(class), Err(e)) => {
                if e.ruby_class() != class {
                    failures.push(format!(
                        "{name}: Rails raised {class}, Rust {} ({e})\n  {src:?}",
                        e.ruby_class()
                    ));
                }
            }
            (_, Err(e)) => failures.push(format!(
                "{name}: Rails loaded it, Rust raised {} ({e:?})\n  {src:?}",
                e.ruby_class()
            )),
            (_, Ok(v)) => {
                if describe(&v) != f["value"] {
                    failures.push(format!(
                        "{name}: value\n  rails: {}\n  rust:  {}\n  {src:?}",
                        f["value"],
                        describe(&v)
                    ));
                    continue;
                }
                let dump = f["dump"].as_str().unwrap();
                let redump = yaml::encode_ruby(&yaml::decode_ruby(src).unwrap());
                if redump != dump {
                    failures.push(format!(
                        "{name}: dump\n  rails: {:?}\n  rust:  {:?}",
                        f["dump"],
                        redump
                    ));
                }
                let encoded = v.encode_json().map(|text| serde_json::from_str::<Json>(&text).unwrap());
                for (method, result) in [("as_json", v.as_json()), ("encode_json", encoded)] {
                    match (&f["json"], result) {
                        (Json::Null, Err(e)) if f["json_error"] == e.ruby_class() => {}
                        (want, Ok(got)) if *want == got => {}
                        (want, got) => failures.push(format!(
                            "{name}: {method}\n  rails: {want}\n  rust:  {got:?}"
                        )),
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ from Psych:\n{}",
        failures.len(),
        list.len(),
        failures.join("\n")
    );
}

#[test]
fn stored_yaml_encodes_complex_keys_and_binary_like_rails() {
    let doc = yaml::decode("? [a, 1, {a: yes}]\n: !!binary Zg\n").unwrap();
    assert_eq!(doc.as_json().unwrap(), json!({"[\"a\", 1, {\"a\" => true}]": "f"}));
    assert_eq!(yaml::encode(&doc), "---\n? - a\n  - 1\n  - a: true\n: f\n");
    assert_eq!(yaml::decode(&yaml::encode(&doc)).unwrap(), doc);
    let bytes = yaml::decode("!!binary Yf9i").unwrap();
    let error = bytes.as_json().unwrap_err();
    assert_eq!(error.ruby_class(), "JSON::GeneratorError");
    assert_eq!(error.ruby_message(), "Invalid Unicode [ff 62] at 1");
    assert_eq!(yaml::decode("!!int '012'").unwrap(), Value::Int(10));
}

#[test]
fn time_with_zone_can_rebuild_a_missing_local_time() {
    let doc = yaml::decode("!ruby/object:ActiveSupport::TimeWithZone\nzone: !ruby/object:ActiveSupport::TimeZone\n  name: UTC\nutc: 2023-01-01 00:00:00 Z").unwrap();
    assert_eq!(doc.as_json().unwrap(), json!("2023-01-01T00:00:00Z"));
}

#[test]
fn psych_column_documents_round_trip_byte_for_byte() {
    let mut errors = vec![];
    for line in include_str!("../fixtures/column_yaml.jsonl").lines() {
        let expected: String = serde_json::from_str(line).unwrap();
        let actual = yaml::decode(&expected).map(|v| yaml::encode(&v));
        if actual.as_ref() != Ok(&expected) {
            errors.push((expected, actual));
        }
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

/// Generate with fixtures/seeded_yaml.rb on the Rails test database.
#[test]
#[ignore = "requires YAML_CORPUS from a seeded Canvas database"]
fn serialized_columns_match_psych() {
    let corpus = std::fs::read_to_string(std::env::var("YAML_CORPUS").unwrap()).unwrap();
    assert!(!corpus.is_empty());
    let mut failures = Vec::new();
    for (index, line) in corpus.lines().enumerate() {
        let (source, raw, dump, error): (String, String, Option<String>, Option<String>) =
            serde_json::from_str(line).unwrap();
        let decoded = match source.as_str() {
            "delayed_jobs.handler" | "failed_jobs.handler" => yaml::decode_job(&raw),
            _ => yaml::decode_ruby(&raw),
        };
        let result = decoded.map(|v| yaml::encode_ruby(&v));
        let matches = match result {
            Ok(actual) => dump.as_ref() == Some(&actual),
            Err(e) => error.as_deref() == Some(e.ruby_class()),
        };
        if !matches {
            failures.push((index + 1, source));
        }
    }
    assert!(failures.is_empty(), "Psych mismatches by line and column {failures:?}");
}

#[test]
fn partial_times_reconstruct_utc_and_wall_clock_with_zone_rules() {
    for line in include_str!("../fixtures/partial_times.jsonl").lines() {
        let (raw, dump): (String, String) = serde_json::from_str(line).unwrap();
        assert_eq!(yaml::encode(&yaml::decode(&raw).unwrap()), dump);
    }
}

#[test]
fn psych_large_integers_keep_numeric_type_and_exact_digits() {
    use canvas_core::yaml::{decode, encode};
    for (raw, decimal) in [
        ("18446744073709551615", "18446744073709551615"),
        ("18446744073709551616", "18446744073709551616"),
        ("-9_223_372_036_854_775_809", "-9223372036854775809"),
        ("0x10000000000000000", "18446744073709551616"),
        ("+12345678901234567890123456789012345678901234567890", "12345678901234567890123456789012345678901234567890"),
    ] {
        let value = decode(raw).unwrap();
        assert_eq!(encode(&value), format!("--- {decimal}\n"));
        assert_eq!(value.encode_json().unwrap(), decimal);
        // The in-memory serde_json view is limited to u64 and f64.
        let json = value.as_json().unwrap();
        if decimal.parse::<u64>().is_ok() {
            assert_eq!(json.to_string(), decimal);
        } else {
            assert_eq!(json.as_f64(), decimal.parse::<f64>().ok());
        }
        assert_eq!(decode(&format!("'{raw}'")).unwrap().as_str(), Some(raw));
    }
}

#[test]
fn yaml_json_preserves_integer_tokens_even_beyond_finite_floats() {
    let huge = "9".repeat(400);
    let raw = format!("{{numbers: [0x10000000000000000, -9223372036854775809, {huge}, '{huge}']}}");
    let value = yaml::decode(&raw).unwrap();
    let expected = format!(r#"{{"numbers":[18446744073709551616,-9223372036854775809,{huge},"{huge}"]}}"#);
    assert_eq!(value.encode_json().unwrap(), expected);
}

#[test]
fn json_hash_collisions_keep_the_last_value_at_the_first_key_position() {
    let value = yaml::decode("---\n:x: 1\ny: '18446744073709551616'\nx: 18446744073709551616\n").unwrap();
    assert_eq!(value.encode_json().unwrap(), r#"{"x":18446744073709551616,"y":"18446744073709551616"}"#);
}
