//! Differential check against Psych 5.3 / libyaml 0.2.2. Each corpus line is
//! `{"v": <tagged value>, "w": null|-1, "y": <Psych.dump bytes>}` from
//! `rust/scripts/yaml-fuzz/gen.rb`; the Rust emitter must write the same
//! bytes. The committed corpus covers the named shapes; set
//! `YAML_FUZZ_CORPUS=a.jsonl,b.jsonl` to run a generated one as well.

use base64::Engine as _;
use canvas_core::yaml::{Date, RubyValue, Time, encode_ruby, encode_ruby_unwrapped};
use serde_json::Value as J;

fn time(a: &[J]) -> Time {
    let n = |i: usize| a[i].as_i64().unwrap();
    Time {
        year: n(0) as i32,
        month: n(1) as u8,
        day: n(2) as u8,
        hour: n(3) as u8,
        min: n(4) as u8,
        sec: n(5) as u8,
        nsec: n(6) as u32,
        utc: a[7].as_bool().unwrap(),
        utc_offset: n(8) as i32,
    }
}

fn pairs(j: &J) -> Vec<(RubyValue, RubyValue)> {
    j.as_array().unwrap().iter().map(|p| (value(&p[0]), value(&p[1]))).collect()
}

fn value(j: &J) -> RubyValue {
    let a = j.as_array().unwrap();
    let s = |i: usize| a[i].as_str().unwrap().to_string();
    match a[0].as_str().unwrap() {
        "nil" => RubyValue::Nil,
        "bool" => RubyValue::Bool(a[1].as_bool().unwrap()),
        "int" => {
            let t = s(1);
            t.parse::<i64>().map(RubyValue::Int).unwrap_or_else(|_| RubyValue::UInt(t.parse().unwrap()))
        }
        "float" => RubyValue::Float(f64::from_bits(u64::from_str_radix(&s(1), 16).unwrap())),
        "bigdec" => RubyValue::BigDecimal(s(1)),
        "str" => RubyValue::Str(s(1)),
        "bin" => RubyValue::Binary(base64::engine::general_purpose::STANDARD.decode(s(1)).unwrap()),
        "sym" => RubyValue::Symbol(s(1)),
        "date" => RubyValue::Date(Date {
            year: a[1].as_i64().unwrap() as i32,
            month: a[2].as_i64().unwrap() as u8,
            day: a[3].as_i64().unwrap() as u8,
        }),
        "time" => RubyValue::Time(time(&a[1..])),
        "datetime" => RubyValue::DateTime(time(&a[1..])),
        "arr" => RubyValue::Array(a[1].as_array().unwrap().iter().map(value).collect()),
        "hash" => RubyValue::Hash(pairs(&a[1])),
        "hwia" => RubyValue::HashWithIndifferentAccess(pairs(&a[1])),
        "obj" => RubyValue::Object { class: s(1), ivars: pairs(&a[2]) },
        "anchor" => RubyValue::Anchor(a[1].as_u64().unwrap() as u32, Box::new(value(&a[2]))),
        "alias" => RubyValue::Alias(a[1].as_u64().unwrap() as u32),
        t => panic!("unknown tag {t}"),
    }
}

fn run(corpus: &str, name: &str) -> (usize, Vec<String>) {
    let mut diffs = Vec::new();
    let mut n = 0;
    for line in corpus.lines().filter(|l| !l.is_empty()) {
        let c: J = serde_json::from_str(line).unwrap();
        let v = value(&c["v"]);
        let got = if c["w"].is_null() { encode_ruby(&v) } else { encode_ruby_unwrapped(&v) };
        let want = c["y"].as_str().unwrap();
        n += 1;
        if got != want {
            diffs.push(format!("{name}#{}\n  value: {}\n  psych: {want:?}\n  rust:  {got:?}", c["i"], c["v"]));
        }
    }
    (n, diffs)
}

#[test]
fn matches_psych_byte_for_byte() {
    let mut total = 0;
    let mut diffs = Vec::new();
    let (n, d) = run(include_str!("fixtures/psych_fuzz_named.jsonl"), "named");
    total += n;
    diffs.extend(d);
    if let Ok(paths) = std::env::var("YAML_FUZZ_CORPUS") {
        for p in paths.split(',').filter(|p| !p.is_empty()) {
            let (n, d) = run(&std::fs::read_to_string(p).unwrap(), p);
            total += n;
            diffs.extend(d);
        }
    }
    if let Ok(out) = std::env::var("YAML_FUZZ_DIFFS") {
        std::fs::write(out, diffs.join("\n")).unwrap();
    }
    eprintln!("psych fuzz: {total} cases, {} diffs", diffs.len());
    assert!(diffs.is_empty(), "{} of {total} differ:\n{}", diffs.len(), diffs.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
}
