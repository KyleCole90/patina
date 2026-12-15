//! Session cookie read/mutate/seal and CSRF cookie helpers built directly on
//! `canvas_core::cookie`, `canvas_core::marshal`, and `canvas_core::csrf`
//! (never a second session codec), plus open-redirect protection matching
//! `AuthenticationMethods#clean_return_to`.
//!
//! `SessionVal` is a `Send`-safe mirror of `canvas_core::marshal::Value` so
//! axum `Send` futures can hold a `SessionHash` across `.await` points while
//! delegating all Marshal encoding/decoding and AES-CBC+HMAC+zlib cookie crypto
//! strictly to `canvas_core`.

pub use canvas_web_core::routes::auth::session_cookie::*;

use canvas_core::cookie::CookieKey;

/// `Login::Shared#force_login_after_logout?`: `session.delete(:just_logged_out)`,
/// then whether that Time is under a minute old. Only logout writes the key,
/// always a Time.
pub fn force_login_after_logout(sess: &mut SessionHash, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Some((secs, nsec)) = sess.delete("just_logged_out").and_then(|t| t.as_time()) else {
        return false;
    };
    let cutoff = now - chrono::Duration::minutes(1);
    (secs, nsec) > (cutoff.timestamp(), cutoff.timestamp_subsec_nanos())
}

pub fn marshal_str_array(items: &[String]) -> SessionVal {
    SessionVal::Array(items.iter().map(|s| SessionVal::str_utf8(s)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;

    #[test]
    fn session_hash_round_trips_through_core_cookie() {
        let key = CookieKey::new("0123456789abcdef0123456789abcdef0123456789abcdef").unwrap();
        let now = 1_700_000_000i64;
        let mut sh = SessionHash::default();
        sh.set_str("pseudonym_credentials", "tok_abc");
        sh.set_i64("pseudonym_credentials_id", 42);
        sh.set_i64("login_aac", 7);
        let hdr = sh.to_set_cookie(&key, now);
        let s = hdr.to_str().unwrap();
        let raw_val = s
            .strip_prefix("_normandy_session=")
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let parsed = session::read(&key, raw_val, now + 5)
            .expect("session::read must accept our cookie");
        assert_eq!(
            parsed.credentials,
            Some((canvas_core::id::GlobalId(42), "tok_abc".into()))
        );
        assert!(parsed.session_id.is_some());
    }

    #[test]
    fn clean_return_to_stays_on_this_origin() {
        let origin = "http://www.example.com";
        assert_eq!(
            clean_return_to("/courses/1?x=2#top", origin),
            Some("http://www.example.com/courses/1?x=2#top".into())
        );
        assert_eq!(
            clean_return_to("http://www.example.com/courses/1", origin),
            Some("http://www.example.com/courses/1".into())
        );
        assert_eq!(
            clean_return_to("/courses/1/files/42/download", origin),
            Some("http://www.example.com/courses/1/files/42".into())
        );
        // other hosts keep only their path, on this origin
        assert_eq!(
            clean_return_to("/accounts/1?term[]=one&term[key]=two", origin),
            Some("http://www.example.com/accounts/1?term[]=one&term[key]=two".into())
        );
        assert_eq!(clean_return_to("/accounts[1]?x=one", origin), None);
        let phish = Some("http://www.example.com/phish".to_string());
        assert_eq!(clean_return_to("https://evil.com/phish", origin), phish);
        assert_eq!(clean_return_to("//evil.com/phish", origin), phish);
        assert_eq!(clean_return_to("/\\evil.com", origin), None);
        assert_eq!(clean_return_to("javascript:alert(1)", origin), None);
        assert_eq!(clean_return_to("/ok\r\nSet-Cookie: bad=1", origin), None);
        assert_eq!(clean_return_to("/a%zz", origin), None);
        assert_eq!(clean_return_to("http://www.example.com.evil.com", origin), None);
    }
}
