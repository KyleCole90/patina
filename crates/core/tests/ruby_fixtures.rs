//! Checks canvas-core against fixtures that real Ruby produced
//! (`fixtures/generate.rb`). `rust_cookies.json` goes the other way: Rust
//! writes it and `fixtures/check_rust.rb` has Ruby read it back.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use canvas_core::cookie::{CookieError, CookieKey, rack_escape, rack_unescape};
use canvas_core::csrf;
use canvas_core::marshal::{self, Encoding, Error, RHash, Value};
use serde_json::{Value as Json, json};

fn fixture(name: &str) -> Json {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn unhex(s: &Json) -> Vec<u8> {
    let s = s.as_str().unwrap();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The same description `support.rb#describe` gives in Ruby.
fn describe(v: &Value, seen: &mut HashMap<*const (), usize>) -> Json {
    let remember = |ptr: *const (), seen: &mut HashMap<*const (), usize>| -> Option<Json> {
        if let Some(i) = seen.get(&ptr) {
            return Some(json!(["ref", i]));
        }
        seen.insert(ptr, seen.len());
        None
    };
    match v {
        Value::Nil => json!(["nil"]),
        Value::Bool(b) => json!([b.to_string()]),
        Value::Int(n) => json!(["int", n.to_string()]),
        Value::Bignum(n) => {
            remember(Rc::as_ptr(n).cast(), seen).unwrap_or_else(|| json!(["int", n.to_string()]))
        }
        Value::Float(n) => {
            remember(Rc::as_ptr(n).cast(), seen).unwrap_or_else(|| json!(["float", format!("{:016x}", n.to_bits())]))
        }
        Value::Symbol(s) => json!(["sym", s]),
        Value::Str(s) => remember(Rc::as_ptr(s).cast(), seen).unwrap_or_else(|| {
            let enc = match s.encoding {
                Encoding::Utf8 => "UTF-8",
                Encoding::UsAscii => "US-ASCII",
                Encoding::Binary => "ASCII-8BIT",
            };
            json!(["str", enc, hex(&s.bytes)])
        }),
        Value::Array(a) => remember(Rc::as_ptr(a).cast(), seen).unwrap_or_else(|| {
            json!([
                "array",
                a.iter().map(|v| describe(v, seen)).collect::<Vec<_>>()
            ])
        }),
        Value::Hash(h) => remember(Rc::as_ptr(h).cast(), seen).unwrap_or_else(|| {
            let entries: Vec<_> = h
                .entries
                .iter()
                .map(|(k, v)| json!([describe(k, seen), describe(v, seen)]))
                .collect();
            json!([
                "hash",
                entries,
                h.default.as_ref().map(|d| describe(d, seen))
            ])
        }),
        Value::Time(t) => remember(Rc::as_ptr(t).cast(), seen).unwrap_or_else(|| {
            let (secs, nsec) = t.unix().unwrap();
            let offset = t.ivar("offset").and_then(Value::as_i64).unwrap_or(0);
            let zone = match t.ivar("zone") {
                Some(Value::Str(z)) => json!(String::from_utf8(z.bytes.clone()).unwrap()),
                _ => Json::Null,
            };
            json!(["time", secs, nsec, t.is_utc(), offset, zone])
        }),
    }
}

fn describe_root(v: &Value) -> Json {
    describe(v, &mut HashMap::new())
}

#[test]
fn ruby_marshal_decodes_to_described_value_and_reencodes_identically() {
    let fixtures = fixture("marshal.json");
    for f in fixtures.as_array().unwrap() {
        let name = f["name"].as_str().unwrap();
        let bytes = unhex(&f["hex"]);
        let v = marshal::decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(describe_root(&v), f["value"], "{name}: decoded value");
        assert_eq!(
            hex(&marshal::encode(&v)),
            hex(&bytes),
            "{name}: re-encoded bytes"
        );
    }
    assert!(fixtures.as_array().unwrap().len() >= 60);
}

#[test]
fn marshal_outside_the_subset_is_an_error() {
    for f in fixture("unsupported.json").as_array().unwrap() {
        let name = f["name"].as_str().unwrap();
        let result = marshal::decode(&unhex(&f["hex"]));
        assert!(result.is_err(), "{name}: decoded to {result:?}");
    }
}

#[test]
fn unsupported_errors_name_the_problem() {
    let by_name = |n: &str| {
        let all = fixture("unsupported.json");
        let f = all
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == n)
            .unwrap()
            .clone();
        marshal::decode(&unhex(&f["hex"])).unwrap_err()
    };
    assert_eq!(by_name("object"), Error::Unsupported("type byte 'o'".into()));
    assert_eq!(by_name("truncated"), Error::Truncated);
    assert_eq!(by_name("trailing_bytes"), Error::TrailingBytes);
    assert_eq!(by_name("bad_version"), Error::Version(4, 7));
    assert_eq!(by_name("bad_link"), Error::BadLink(1));
}

#[test]
fn ruby_cookies_open_to_ruby_marshal_bytes_and_reseal_identically() {
    for f in fixture("cookies.json").as_array().unwrap() {
        let name = f["name"].as_str().unwrap();
        let key = CookieKey::new(f["secret"].as_str().unwrap()).unwrap();
        let value = f["value"].as_str().unwrap();
        if let Some(escaped) = f["escaped"].as_str() {
            assert_eq!(
                rack_unescape(escaped).as_deref(),
                Some(value),
                "{name}: rack unescape"
            );
            assert_eq!(rack_escape(value), escaped, "{name}: rack escape");
        }
        let opened = key.open(value).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(
            hex(&opened.plain),
            f["marshal_hex"].as_str().unwrap(),
            "{name}: plaintext"
        );
        assert_eq!(value.contains(' '), f["compressed"].as_bool().unwrap());
        marshal::decode(&opened.plain).unwrap_or_else(|e| panic!("{name}: marshal {e:?}"));

        // The IV and timestamp are in the cookie, so sealing again must give Ruby's bytes.
        let iv = base64_url(value.split(['.', ' ']).next().unwrap());
        let resealed = key.seal(
            &opened.plain,
            iv.try_into().unwrap(),
            opened.timestamp.unwrap(),
        );
        assert_eq!(resealed, value, "{name}: resealed cookie");
    }
}

#[test]
fn tampered_cookie_mac_is_rejected() {
    let all = fixture("cookies.json");
    let f = &all[0];
    let key = CookieKey::new(f["secret"].as_str().unwrap()).unwrap();
    let value = f["value"].as_str().unwrap();
    let tamper = |part: usize, edit: &dyn Fn(&mut Vec<u8>)| {
        let (iv, rest) = value.split_once(' ').unwrap();
        let mut rest: Vec<String> = rest.split('.').map(String::from).collect();
        let mut bytes = base64_url(&rest[part]);
        edit(&mut bytes);
        rest[part] = b64_url_encode(&bytes);
        format!("{iv} {}", rest.join("."))
    };
    assert!(key.open(value).is_ok());
    assert_eq!(
        key.open(&tamper(1, &|mac| mac[0] ^= 1)),
        Err(CookieError::Mac)
    );
    // The timestamp is under the MAC too, so expiry can't be extended.
    assert_eq!(
        key.open(&tamper(2, &|ts| ts[3] ^= 1)),
        Err(CookieError::Mac)
    );

    let other = CookieKey::new(&"0".repeat(128)).unwrap();
    assert!(other.open(value).is_err());
}

#[test]
fn ruby_csrf_tokens_unmask_verify_and_remask() {
    let all = fixture("csrf.json");
    for t in all["tokens"].as_array().unwrap() {
        let raw: csrf::Raw = unhex(&t["raw_hex"]).try_into().unwrap();
        let masked: Vec<&str> = t["masked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap())
            .collect();
        for m in &masked {
            assert_eq!(csrf::unmask(m), Some(raw));
            assert!(csrf::verify(masked[0], m));
            let pad = base64_std(m)[..32].try_into().unwrap();
            assert_eq!(&csrf::mask(&raw, pad), m);
        }
        assert_eq!(csrf::unmask(t["long"].as_str().unwrap()), Some(raw));
        for bad in all["invalid"].as_array().unwrap() {
            let bad = bad.as_str().unwrap();
            assert_eq!(csrf::unmask(bad), None, "{bad:?}");
            assert!(!csrf::verify(masked[0], bad));
            assert!(!csrf::verify(bad, bad));
        }
    }
    let other: csrf::Raw = [b'A'; 32];
    let t0 = all["tokens"][0]["masked"][0].as_str().unwrap();
    assert!(!csrf::verify(t0, &csrf::mask(&other, [9; 32])));
}

#[test]
fn fresh_csrf_token_is_base64_text_like_ruby() {
    let raw = csrf::fresh([0xff; 32]);
    assert_eq!(&raw, b"////////////////////////////////");
}

/// Cookies and tokens Rust made, for `check_rust.rb` to read in Ruby. The test
/// fails when the committed file is stale; `UPDATE_RUST_FIXTURES=1` rewrites it.
#[test]
fn rust_cookies_fixture_is_current() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/rust_cookies.json");
    let expected = rust_made();
    let text = serde_json::to_string_pretty(&expected).unwrap() + "\n";
    if std::env::var_os("UPDATE_RUST_FIXTURES").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    // Compare values, not text: serde_json's key order depends on whether
    // another crate in the same build turns on its `preserve_order` feature.
    let on_disk: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or(Json::Null);
    assert_eq!(on_disk, expected, "run with UPDATE_RUST_FIXTURES=1");
}

fn rust_made() -> Json {
    let cookies = fixture("cookies.json");
    let ts = 1_763_820_000;
    let mut out = Vec::new();
    for (i, f) in cookies.as_array().unwrap().iter().enumerate() {
        let secret = f["secret"].as_str().unwrap();
        let key = CookieKey::new(secret).unwrap();
        let session =
            marshal::decode(&key.open(f["value"].as_str().unwrap()).unwrap().plain).unwrap();
        out.push(sealed(
            &format!("{}_resealed", f["name"].as_str().unwrap()),
            secret,
            &session,
            i as u8,
            ts,
        ));
    }

    // A session Ruby never saw: built in Rust, with every supported type.
    let ruby = marshal::decode(&unhex(
        &find(&fixture("marshal.json"), "masquerade_session")["hex"],
    ))
    .unwrap();
    let Value::Hash(h) = &ruby else { panic!() };
    let logged_out = marshal::decode(&unhex(
        &find(&fixture("marshal.json"), "time_now_utc")["hex"],
    ))
    .unwrap();
    let shared = Value::str("shared ✓", Encoding::Utf8);
    let big = Value::int((1 << 62) + 7);
    let mut entries = h.entries.clone();
    entries.extend([
        (
            Value::str("rust_note", Encoding::UsAscii),
            Value::str("Zoë ✓ 日本語 🎉", Encoding::Utf8),
        ),
        (Value::str("just_logged_out", Encoding::UsAscii), logged_out),
        (
            Value::str("ids", Encoding::UsAscii),
            Value::Array(Rc::new(vec![
                big.clone(),
                big,
                Value::int(-(1 << 40)),
                Value::int(-3),
            ])),
        ),
        (
            Value::str("shared", Encoding::UsAscii),
            Value::Array(Rc::new(vec![shared.clone(), shared])),
        ),
        (
            Value::str("bin", Encoding::UsAscii),
            Value::str("\u{1}raw", Encoding::Binary),
        ),
        (
            Value::str("nested", Encoding::UsAscii),
            Value::Hash(Rc::new(RHash {
                entries: vec![(
                    Value::Symbol("count".into()),
                    Value::Hash(Rc::new(RHash {
                        entries: vec![],
                        default: Some(Value::int(0)),
                    })),
                )],
                default: None,
            })),
        ),
        (
            Value::str("flags", Encoding::UsAscii),
            Value::Array(Rc::new(vec![
                Value::Nil,
                Value::Bool(true),
                Value::Bool(false),
                Value::Symbol("count".into()),
            ])),
        ),
    ]);
    let session = Value::Hash(Rc::new(RHash {
        entries,
        default: None,
    }));
    let secret = cookies[0]["secret"].as_str().unwrap();
    out.push(sealed("rust_built", secret, &session, 200, ts));
    let tiny = Value::Hash(Rc::new(RHash {
        entries: vec![(Value::str("user_id", Encoding::UsAscii), Value::int(1))],
        default: None,
    }));
    out.push(sealed("rust_built_uncompressed", secret, &tiny, 201, ts));

    let csrf_fixture = fixture("csrf.json");
    let tokens: Vec<Json> = csrf_fixture["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let raw: csrf::Raw = unhex(&t["raw_hex"]).try_into().unwrap();
            json!({ "ruby_masked": t["masked"][0], "rust_masked": csrf::mask(&raw, [i as u8 * 37; 32]) })
        })
        .collect();
    json!({ "cookies": out, "csrf": tokens })
}

fn sealed(name: &str, secret: &str, session: &Value, iv: u8, ts: u32) -> Json {
    let plain = marshal::encode(session);
    let value = CookieKey::new(secret).unwrap().seal(&plain, [iv; 16], ts);
    json!({ "name": name, "secret": secret, "value": value, "marshal_hex": hex(&plain), "describe": describe_root(session) })
}

fn find<'a>(all: &'a Json, name: &str) -> &'a Json {
    all.as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap()
}

fn base64_url(s: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

fn b64_url_encode(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn base64_std(s: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}
