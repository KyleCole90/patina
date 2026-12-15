//! The parts of the net-ldap gem (0.20) that `AuthenticationProvider::LDAP`
//! uses: `Net::LDAP#bind`, `#search` and `#bind_as` with simple
//! authentication, over plain TCP, `simple_tls` or `start_tls`, and
//! `Net::LDAP::Filter.construct`. Errors carry the Ruby class family and the
//! message Ruby shows, because callers rescue by class and print messages.

pub use canvas_web_core::routes::auth::ldap_net::*;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(test)]
mod tests {
    use super::*;

    fn ber(s: &str) -> Vec<u8> {
        Filter::construct(s).unwrap().to_ber().unwrap()
    }

    #[test]
    fn parses_like_net_ldap() {
        assert_eq!(Filter::construct("(uid=bob)").unwrap(), Filter::Eq("uid".into(), "bob".into()));
        assert_eq!(Filter::construct("uid=bob").unwrap(), Filter::Eq("uid".into(), "bob".into()));
        assert!(Filter::construct("(uid=bob").is_err());
        assert!(Filter::construct("(&)").is_err());
        // a single branch is not wrapped
        assert_eq!(Filter::construct("(&(a=1))").unwrap(), Filter::Eq("a".into(), "1".into()));
        // trailing text is ignored
        assert_eq!(Filter::construct("(a=1)junk").unwrap(), Filter::Eq("a".into(), "1".into()));
        assert_eq!(Filter::construct("( a = b c )").unwrap(), Filter::Eq("a".into(), "b c".into()));
        assert!(Filter::construct("(a=\\zz)").is_err());
    }

    #[test]
    fn encodes_like_net_ldap() {
        assert_eq!(ber("(objectClass=*)"), [&[0x87, 11][..], b"objectClass"].concat());
        assert_eq!(ber("(a=b)"), vec![0xa3, 6, 4, 1, b'a', 4, 1, b'b']);
        assert_eq!(ber("(a=\\2a)"), vec![0xa3, 6, 4, 1, b'a', 4, 1, b'*']);
        assert_eq!(ber("(a=x*y)"), vec![0xa4, 11, 4, 1, b'a', 0x30, 6, 0x80, 1, b'x', 0x82, 1, b'y']);
        assert_eq!(ber("(&(a=1)(b=2)(c=3))")[0], 0xa0);
        assert_eq!(ber("(!(a=1))")[0..2], [0xa2, 8]);
        assert_eq!(ber("(a!=1)")[0..2], [0xa2, 8]);
    }

    #[test]
    fn sanitizes_logins() {
        assert_eq!(sanitized_login("a*b(c)\\"), "a\\2ab\\28c\\29\\5c");
    }
}
