//! The SOAP `context` parameter: the API's session hash, Marshal-dumped and
//! signed by `ActiveSupport::MessageVerifier.new(Canvas::Security
//! .encryption_key, digest: "SHA1")` (`load_session` / `dump_session`).

pub use canvas_web_core::routes::respondus::context::*;

use base64::Engine;
use canvas_core::marshal::Encoding;

use super::soap::RStr;
use chrono::NaiveDateTime;

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "facdd3a131ddd8988b14f6e4e01039c93cfa0160";

    #[test]
    fn dumps_what_ruby_dumps() {
        // Marshal.dump({"user_id" => 30_000, "selection_state" => ["1"]})
        let mut s = Session::default();
        s.set("user_id", SVal::Int(30_000));
        s.set("selection_state", SVal::Array(vec![SVal::Str(SStr::utf8("1"))]));
        let ctx = generate(&s, KEY);
        assert_eq!(
            ctx,
            "BAh7B0kiDHVzZXJfaWQGOgZFVGkCMHVJIhRzZWxlY3Rpb25fc3RhdGUGOwBUWwZJIgYxBjsAVA==--5d7323774b09968b576beb1b5d6159b95da52afd"
        );
        let rstr = RStr { bytes: ctx.into_bytes(), binary: false };
        let Loaded::Session(back) = verify(&rstr, KEY, NaiveDateTime::default()) else { panic!("invalid") };
        assert_eq!(back, s);
        // {"user_id" => 10000000000001, "x" => [nil, true, false, -5, "a".b]}
        let mut s = Session::default();
        s.set("user_id", SVal::Int(10_000_000_000_001));
        let bin = SStr { bytes: b"a".to_vec(), enc: Encoding::Binary };
        s.set("x", SVal::Array(vec![SVal::Nil, SVal::Bool(true), SVal::Bool(false), SVal::Int(-5), SVal::Str(bin)]));
        let ctx = generate(&s, KEY);
        assert!(ctx.starts_with("BAh7B0kiDHVzZXJfaWQGOgZFVGwrCAGgck4YCUkiBngGOwBUWwowVEZp9iIGYQ==--"));
    }

    #[test]
    fn refuses_tampered_and_short_messages() {
        let ctx = generate(&Session::default(), KEY);
        let mut bad = ctx.clone().into_bytes();
        let last = bad.len() - 1;
        bad[last] = if bad[last] == b'0' { b'1' } else { b'0' };
        for b in [bad, b"abc".to_vec(), b"BAh7AA==".to_vec()] {
            assert!(matches!(verify(&RStr { bytes: b, binary: false }, KEY, NaiveDateTime::default()), Loaded::Invalid));
        }
    }
}
