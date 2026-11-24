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

const TIMEOUT: Duration = Duration::from_millis(500);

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
    reader: BufReader<TcpStream>,
}

impl RedisClient {
    /// Connect to Canvas's Redis instance and `SELECT` the active DB.
    pub fn connect(test_mode: bool) -> Result<Self, String> {
        let host = std::env::var("CANVAS_REDIS_HOST").unwrap_or_else(|_| "redis".to_string());
        let port: u16 = std::env::var("CANVAS_REDIS_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(6379);
        let db: u32 = if test_mode {
            std::env::var("PARALLEL_INDEX")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1)
        } else {
            0
        };

        let addr = format!("{host}:{port}")
            .to_socket_addrs()
            .map_err(|e| format!("redis resolve: {e}"))?
            .next()
            .ok_or_else(|| "redis resolve: no addresses".to_string())?;
        let stream =
            TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("redis connect: {e}"))?;
        let _ = stream.set_read_timeout(Some(TIMEOUT));
        let _ = stream.set_write_timeout(Some(TIMEOUT));
        let mut client = RedisClient {
            reader: BufReader::new(stream),
        };
        if db != 0 {
            let db_str = db.to_string();
            let _ = client.cmd(&["SELECT", &db_str])?;
        }
        Ok(client)
    }

    pub fn cmd(&mut self, args: &[&str]) -> Result<Resp, String> {
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
        for arg in args {
            buf.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
            buf.extend_from_slice(arg.as_bytes());
            buf.extend_from_slice(b"\r\n");
        }
        self.reader
            .get_mut()
            .write_all(&buf)
            .map_err(|e| format!("redis write: {e}"))?;
        self.read_resp()
    }

    fn read_line(&mut self) -> Result<String, String> {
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

    fn read_resp(&mut self) -> Result<Resp, String> {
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

    pub fn setex(&mut self, key: &str, ttl_secs: i64, val: &str) -> Result<(), String> {
        let ttl = ttl_secs.to_string();
        match self.cmd(&["SETEX", key, &ttl, val])? {
            Resp::Error(e) => Err(e),
            _ => Ok(()),
        }
    }

    pub fn del(&mut self, key: &str) -> Result<i64, String> {
        Ok(self.cmd(&["DEL", key])?.into_i64().unwrap_or(0))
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
