//! Minimal RESP2 Redis client for `auth` (LoginRegistry lockout/throttle,
//! OAuth2 authorization codes & PKCE challenges, password-reset cooldown,
//! and authentication provider debugging).
//!
//! Reads `config/redis.yml` convention: host `redis` (or `CANVAS_REDIS_HOST`),
//! port `6379` (or `CANVAS_REDIS_PORT`), and DB index `PARALLEL_INDEX` (default `1`
//! in test mode, `0` otherwise). Connects with a short 500ms timeout and fails
//! closed/open matching Canvas's `failsafe:` semantics.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// redis-rb's default `read_timeout` and `write_timeout`.
pub const TIMEOUT: Duration = Duration::from_secs(1);

/// `connect_timeout` from the shipped `config/redis.yml`: unset (redis-rb's
/// 1.0) in test, 0.5 elsewhere.
pub fn connect_timeout(test_mode: bool) -> f64 {
    if test_mode { 1.0 } else { 0.5 }
}

#[derive(Debug, Clone)]
pub enum Resp {
    Simple(String),
    Bulk(Option<Vec<u8>>),
    Int(i64),
    Array(Vec<Resp>),
    Error(String),
}

impl Resp {
    pub fn into_string(self) -> Option<String> {
        match self {
            Resp::Simple(s) => Some(s),
            Resp::Bulk(Some(b)) => String::from_utf8(b).ok(),
            _ => None,
        }
    }

    pub fn into_i64(self) -> Option<i64> {
        match self {
            Resp::Int(n) => Some(n),
            Resp::Bulk(Some(b)) => std::str::from_utf8(&b).ok()?.parse().ok(),
            _ => None,
        }
    }
}

pub struct RedisClient {
    pub reader: BufReader<TcpStream>,
}

/// Host, port and DB: `config/redis.yml`'s convention.
pub fn target(test_mode: bool) -> (String, u16, u32) {
    let host = std::env::var("CANVAS_REDIS_HOST").unwrap_or_else(|_| "redis".to_string());
    let port: u16 = std::env::var("CANVAS_REDIS_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(6379);
    let db: u32 = if test_mode {
        std::env::var("PARALLEL_INDEX").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
    } else {
        0
    };
    (host, port, db)
}

/// redis-rb's `CannotConnectError` for a failed connect or prelude.
#[derive(Debug)]
pub struct ConnectError {
    pub message: String,
    /// The `ErrorReport` message: the error and the causes `Canvas::Errors`
    /// appends.
    pub report: String,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl ConnectError {
    pub fn new(parts: &[String]) -> Self {
        ConnectError { message: parts[0].clone(), report: parts.join(" caused by ") }
    }

    /// The `ErrorReport` message of Rails' `Redis::CannotConnectError`.
    pub fn rails_message(&self) -> Option<String> {
        Some(self.report.clone())
    }
}

/// How a command's connection failed, from the I/O error text.
pub enum Lost {
    Timeout,
    Errno(&'static str),
    Eof,
}

pub fn lost(io: &str) -> Lost {
    if io.contains("timed out") || io.contains("temporarily unavailable") || io.contains("WouldBlock") {
        Lost::Timeout
    } else if io.contains("reset") {
        Lost::Errno("Connection reset by peer")
    } else if io.contains("Broken pipe") {
        Lost::Errno("Broken pipe")
    } else {
        Lost::Eof
    }
}

/// The `Fallback` Rails' Redis call gives when Canvas's Redis can't be
/// reached, for callers that connected through another client.
pub fn unreachable(test_mode: bool) -> crate::api::Fallback {
    match RedisClient::connect_or_raise(test_mode) {
        Err(raised) => raised,
        // the caller's connection failed where this one didn't: a flap
        Ok(_) => {
            let (host, port, db) = target(test_mode);
            let m = format!("EOFError (redis://{host}:{port}/{db})");
            crate::api::Fallback::raised("Redis::ConnectionError", format!("{m} caused by {m} caused by EOFError"))
        }
    }
}

/// A command that failed after connecting: Redis' error reply, or the
/// connection failing mid-command.
#[derive(Debug)]
pub enum CmdError {
    Reply(String),
    Io(String),
}

impl CmdError {
    /// What the Rails call without `failsafe:` raises: see [`reply_error`].
    /// A lost connection raises `Redis::ConnectionError`, a silent one
    /// `Redis::TimeoutError` (redis-rb retries once; this doesn't).
    pub fn raised(self, test_mode: bool) -> crate::api::Fallback {
        let io = match self {
            CmdError::Reply(reply) => return reply_error(&reply, test_mode),
            CmdError::Io(io) => io,
        };
        let (host, port, db) = target(test_mode);
        let url = format!("redis://{host}:{port}/{db}");
        match lost(&io) {
            Lost::Timeout => crate::api::Fallback::raised(
                "Redis::TimeoutError",
                format!("Waited {:?} seconds caused by Waited {:?} seconds", TIMEOUT.as_secs_f64(), TIMEOUT.as_secs_f64()),
            ),
            Lost::Errno(m) => crate::api::Fallback::raised("Redis::ConnectionError", format!("{m} ({url}) caused by {m} ({url}) caused by {m}")),
            Lost::Eof => crate::api::Fallback::raised("Redis::ConnectionError", format!("EOFError ({url}) caused by EOFError ({url}) caused by EOFError")),
        }
    }
}

/// The exception redis-rb raises for an error reply: the class
/// `RedisClient::CommandError.parse` picks by the reply's first word, through
/// redis-rb's `ERROR_MAPPING`, and the message with the server URL
/// `HasConfig#message` appends. Canvas reports the redis-client cause too,
/// whose message has no URL.
pub fn reply_error(reply: &str, test_mode: bool) -> crate::api::Fallback {
    let class = match reply.split(' ').next().unwrap_or("") {
        "WRONGPASS" => "Redis::CannotConnectError",
        "NOPERM" => "Redis::PermissionError",
        "READONLY" => "Redis::ReadOnlyError",
        "MASTERDOWN" => "Redis::ConnectionError",
        "WRONGTYPE" => "Redis::WrongTypeError",
        "OOM" => "Redis::OutOfMemoryError",
        "NOSCRIPT" => "Redis::NoScriptError",
        _ => "Redis::CommandError",
    };
    let (host, port, db) = target(test_mode);
    let reply = reply.trim();
    crate::api::Fallback::raised(class, format!("{reply} (redis://{host}:{port}/{db}) caused by {reply}"))
}

impl RedisClient {
    /// Connect to Canvas's Redis instance and `SELECT` the active DB.
    pub fn connect(test_mode: bool) -> Result<Self, String> {
        Self::open(test_mode).map_err(|e| e.to_string())
    }

    /// [`RedisClient::connect`] where Rails' command has no `failsafe:`: a
    /// refused connection raises `Redis::CannotConnectError` as Rails does.
    pub fn connect_or_raise(test_mode: bool) -> Result<Self, crate::api::Fallback> {
        Self::open(test_mode).map_err(|e| crate::api::Fallback::raised("Redis::CannotConnectError", e.report))
    }

    pub fn open(test_mode: bool) -> Result<Self, ConnectError> {
        let (host, port, db) = target(test_mode);
        let url = format!("redis://{host}:{port}/{db}");
        let addr = match format!("{host}:{port}").to_socket_addrs() {
            Ok(mut a) => a.next(),
            Err(e) => {
                // `getaddrinfo: <gai_strerror>`
                let e = e.to_string();
                let reason = e.split_once("information: ").map_or(e.as_str(), |(_, r)| r);
                let m = format!("getaddrinfo: {reason}");
                return Err(ConnectError::new(&[format!("{m} ({url})"), format!("{m} ({url})"), m.clone(), m]));
            }
        };
        let Some(addr) = addr else {
            let m = "getaddrinfo: Name or service not known".to_string();
            return Err(ConnectError::new(&[format!("{m} ({url})"), format!("{m} ({url})"), m.clone(), m]));
        };
        let limit = connect_timeout(test_mode);
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs_f64(limit)).map_err(|e| {
            let errno = match e.kind() {
                std::io::ErrorKind::ConnectionRefused => format!("Connection refused - connect(2) for {addr}"),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                    format!("Connection timed out - user specified timeout for {addr}: {limit:?}s")
                }
                _ => format!("{e} - connect(2) for {addr}"),
            };
            if e.kind() == std::io::ErrorKind::ConnectionRefused {
                ConnectError::new(&[format!("{errno} ({url})"), errno.clone(), errno])
            } else {
                ConnectError::new(&[format!("{errno} ({url})"), format!("{errno} ({url})"), errno])
            }
        })?;
        let _ = stream.set_read_timeout(Some(TIMEOUT));
        let _ = stream.set_write_timeout(Some(TIMEOUT));
        let mut client = RedisClient {
            reader: BufReader::new(stream),
        };
        // the prelude: a failure here is a `CannotConnectError`
        if db != 0 {
            let db_str = db.to_string();
            match client.cmd(&["SELECT", &db_str]) {
                Ok(Resp::Error(reply)) => {
                    let m = format!("{} ({url})", reply.trim());
                    return Err(ConnectError::new(&[format!("{m} ({url})"), format!("{m} ({url})"), m, reply.trim().to_string()]));
                }
                Ok(_) => {}
                Err(io) => {
                    let parts = match lost(&io) {
                        Lost::Timeout => {
                            let m = format!("Waited {:?} seconds", TIMEOUT.as_secs_f64());
                            vec![format!("{m} ({url})"), format!("{m} ({url})"), m]
                        }
                        Lost::Errno(m) => vec![format!("{m} ({url}) ({url})"), format!("{m} ({url}) ({url})"), format!("{m} ({url})"), m.to_string()],
                        Lost::Eof => {
                            let m = format!("EOFError ({url})");
                            vec![format!("{m} ({url})"), format!("{m} ({url})"), m, "EOFError".to_string()]
                        }
                    };
                    return Err(ConnectError::new(&parts));
                }
            }
        }
        Ok(client)
    }

    pub fn cmd(&mut self, args: &[&str]) -> Result<Resp, String> {
        let raw: Vec<&[u8]> = args.iter().map(|s| s.as_bytes()).collect();
        self.cmd_bytes(&raw)
    }

    pub fn cmd_bytes(&mut self, args: &[&[u8]]) -> Result<Resp, String> {
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
        for arg in args {
            buf.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
            buf.extend_from_slice(arg);
            buf.extend_from_slice(b"\r\n");
        }
        self.reader
            .get_mut()
            .write_all(&buf)
            .map_err(|e| format!("redis write: {e}"))?;
        self.read_resp()
    }

    pub fn get_bytes(&mut self, key: &str) -> Result<Option<Vec<u8>>, String> {
        match self.cmd_bytes(&[b"GET", key.as_bytes()])? {
            Resp::Bulk(b) => Ok(b),
            _ => Ok(None),
        }
    }

    pub fn read_line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .map_err(|e| format!("redis read: {e}"))?;
        if line.ends_with("\r\n") {
            line.truncate(line.len() - 2);
        } else if line.ends_with('\n') {
            line.truncate(line.len() - 1);
        }
        Ok(line)
    }

    pub fn read_resp(&mut self) -> Result<Resp, String> {
        let line = self.read_line()?;
        let Some((prefix, rest)) = line.split_at_checked(1) else {
            return Err("redis eof".into());
        };
        match prefix {
            "+" => Ok(Resp::Simple(rest.to_string())),
            "-" => Ok(Resp::Error(rest.to_string())),
            ":" => Ok(Resp::Int(
                rest.parse().map_err(|_| format!("redis bad int: {rest}"))?,
            )),
            "$" => {
                let len: i64 = rest
                    .parse()
                    .map_err(|_| format!("redis bad bulk len: {rest}"))?;
                if len < 0 {
                    return Ok(Resp::Bulk(None));
                }
                let mut data = vec![0u8; len as usize];
                self.reader
                    .read_exact(&mut data)
                    .map_err(|e| format!("redis read bulk: {e}"))?;
                let mut crlf = [0u8; 2];
                self.reader
                    .read_exact(&mut crlf)
                    .map_err(|e| format!("redis read crlf: {e}"))?;
                Ok(Resp::Bulk(Some(data)))
            }
            "*" => {
                let len: i64 = rest
                    .parse()
                    .map_err(|_| format!("redis bad array len: {rest}"))?;
                if len < 0 {
                    return Ok(Resp::Array(Vec::new()));
                }
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(self.read_resp()?);
                }
                Ok(Resp::Array(items))
            }
            other => Err(format!("redis unexpected prefix: {other}")),
        }
    }

    pub fn get(&mut self, key: &str) -> Result<Option<String>, String> {
        Ok(self.cmd(&["GET", key])?.into_string())
    }

    /// A command whose error reply is an error.
    pub fn checked(&mut self, args: &[&str]) -> Result<Resp, CmdError> {
        match self.cmd(args).map_err(CmdError::Io)? {
            Resp::Error(e) => Err(CmdError::Reply(e)),
            r => Ok(r),
        }
    }

    pub fn setex(&mut self, key: &str, ttl_secs: i64, val: &str) -> Result<(), CmdError> {
        let ttl = ttl_secs.to_string();
        self.checked(&["SETEX", key, &ttl, val]).map(drop)
    }

    /// `redis.set(key, val, ex: ttl)`: `SET key val EX ttl`.
    pub fn set_ex(&mut self, key: &str, ttl_secs: i64, val: &str) -> Result<(), CmdError> {
        let ttl = ttl_secs.to_string();
        self.checked(&["SET", key, val, "EX", &ttl]).map(drop)
    }

    pub fn del(&mut self, key: &str) -> Result<i64, CmdError> {
        Ok(self.checked(&["DEL", key])?.into_i64().unwrap_or(0))
    }

    pub fn hget(&mut self, key: &str, field: &str) -> Result<Option<String>, String> {
        Ok(self.cmd(&["HGET", key, field])?.into_string())
    }

    pub fn hset(&mut self, key: &str, field: &str, val: &str) -> Result<(), String> {
        match self.cmd(&["HSET", key, field, val])? {
            Resp::Error(e) => Err(e),
            _ => Ok(()),
        }
    }

    pub fn hincrby(&mut self, key: &str, field: &str, delta: i64) -> Result<i64, String> {
        let d = delta.to_string();
        Ok(self.cmd(&["HINCRBY", key, field, &d])?.into_i64().unwrap_or(0))
    }

    pub fn expire(&mut self, key: &str, ttl_secs: i64) -> Result<(), String> {
        let ttl = ttl_secs.to_string();
        let _ = self.cmd(&["EXPIRE", key, &ttl])?;
        Ok(())
    }

    pub fn ttl(&mut self, key: &str) -> Result<i64, String> {
        Ok(self.cmd(&["TTL", key])?.into_i64().unwrap_or(-1))
    }
}
