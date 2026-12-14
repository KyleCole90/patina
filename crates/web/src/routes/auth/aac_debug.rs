//! `AuthenticationProvider#debugging?`, `#debug_get` and `#debug_set`: the
//! login-debugging state a login flow writes while an admin watches it
//! (`provider_debugging.rs` starts, shows and stops it).

use super::redis_client::RedisClient;

const DEBUG_EXPIRE_SECS: &str = "1800";

/// One provider's debugging keys, `auth_provider_debugging/<global id>/<key>`.
pub(super) struct AacDebug {
    redis: Option<RedisClient>,
    gid: i64,
}

impl AacDebug {
    pub(super) fn new(test_mode: bool, gid: i64) -> AacDebug {
        AacDebug { redis: RedisClient::connect(test_mode).ok(), gid }
    }

    fn key(&self, name: &str) -> String {
        format!("auth_provider_debugging/{}/{name}", self.gid)
    }

    /// `debug_get(key)` (`failsafe: nil`).
    pub(super) fn get(&mut self, name: &str) -> Option<String> {
        let key = self.key(name);
        self.redis.as_mut()?.get(&key).ok().flatten()
    }

    /// `debugging?`: a `debugging` key is set.
    pub(super) fn debugging(&mut self) -> bool {
        self.get("debugging").is_some()
    }

    /// `debug_set(key, value, overwrite:)`: `SET key value EX 1800 [NX]`,
    /// true when Redis stored it.
    pub(super) fn set(&mut self, name: &str, value: &str, overwrite: bool) -> bool {
        let key = self.key(name);
        let Some(r) = self.redis.as_mut() else { return false };
        let mut args = vec!["SET", key.as_str(), value, "EX", DEBUG_EXPIRE_SECS];
        if !overwrite {
            args.push("NX");
        }
        matches!(r.cmd(&args), Ok(super::redis_client::Resp::Simple(_)))
    }
}
