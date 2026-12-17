//! Database bootstrap tasks. The console owns setting writes and cache
//! invalidation. Do not pass a different database to a child process.
use crate::Result;
use canvas_core::{
    security::Sha1,
    yaml::{self, Value as YamlValue},
};
use canvas_web_core::routes::auth::{crypto::random_hex, redis_client::RedisClient};
use md5::Digest;
use sqlx::PgPool;
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn setting(url: &str, name: &str, value: &str) -> Result<()> {
    let line = format!("setting set {name} {}", serde_json::to_string(value)?);
    let status =
        Command::new(env::var_os("CANVAS_CONSOLE").unwrap_or_else(|| "canvas-console".into()))
            .env("DATABASE_URL", url)
            .args(["-c", &line])
            .stdout(Stdio::null())
            .status()?;
    if !status.success() {
        return Err(format!("unable to set {name}").into());
    }
    Ok(())
}

async fn set_setting(pool: &PgPool, url: &str, name: &str, value: &str) -> Result<()> {
    if env::var_os("CANVAS_CONSOLE").is_some() {
        return setting(url, name, value);
    }
    let mut tx = canvas_db::shards::begin_write(pool).await?;
    let old: Option<Option<String>> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name=$1 FOR UPDATE")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
    match old {
        None => {
            sqlx::query(
                "INSERT INTO settings(name,value,created_at,updated_at)
                 VALUES ($1,$2,now() AT TIME ZONE 'UTC',now() AT TIME ZONE 'UTC')",
            )
            .bind(name)
            .bind(value)
            .execute(&mut *tx)
            .await?;
        }
        Some(prev) if prev.as_deref() != Some(value) => {
            sqlx::query(
                "UPDATE settings SET value=$2,updated_at=now() AT TIME ZONE 'UTC' WHERE name=$1",
            )
            .bind(name)
            .bind(value)
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    tx.commit().await?;
    let test_mode = env::var("RAILS_ENV").as_deref() == Ok("test");
    if let Ok(mut cache) = RedisClient::connect(test_mode) {
        let _ = cache.del("all_settings");
        let _ = cache.del("rails80:all_settings");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
enum ErbVal {
    Str(String),
    Int(i64),
    Bool(bool),
    Nil,
}

impl ErbVal {
    fn is_truthy(&self) -> bool {
        !matches!(self, Self::Nil | Self::Bool(false))
    }

    fn as_int(&self) -> Result<i64> {
        match self {
            Self::Int(n) => Ok(*n),
            Self::Str(s) => Ok(s.trim().parse::<i64>().unwrap_or(0)),
            Self::Nil | Self::Bool(_) => Ok(0),
        }
    }

    fn render(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Int(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Nil => String::new(),
        }
    }
}

struct ErbParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ErbParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        self.bytes[self.pos..].starts_with(s.as_bytes())
    }

    fn eat(&mut self, s: &str) -> bool {
        self.skip_ws();
        if self.starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    fn parse_expr(&mut self) -> Result<ErbVal> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<ErbVal> {
        let mut left = self.parse_add()?;
        while self.eat("||") {
            let right = self.parse_add()?;
            if !left.is_truthy() {
                left = right;
            }
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<ErbVal> {
        let mut left = self.parse_mul()?;
        loop {
            self.skip_ws();
            if self.starts_with("+") {
                self.pos += 1;
                let right = self.parse_mul()?;
                left = match (left, right) {
                    (ErbVal::Str(a), ErbVal::Str(b)) => ErbVal::Str(a + &b),
                    (a, b) => ErbVal::Int(
                        a.as_int()?
                            .checked_add(b.as_int()?)
                            .ok_or("integer overflow in ERB")?,
                    ),
                };
            } else if self.starts_with("-") {
                self.pos += 1;
                let right = self.parse_mul()?;
                left = ErbVal::Int(
                    left.as_int()?
                        .checked_sub(right.as_int()?)
                        .ok_or("integer overflow in ERB")?,
                );
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<ErbVal> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            let op = match self.peek() {
                Some(b @ (b'*' | b'/' | b'%')) => b,
                _ => break,
            };
            self.pos += 1;
            let right = self.parse_unary()?;
            let a = left.as_int()?;
            let b = right.as_int()?;
            left = ErbVal::Int(match op {
                b'*' => a.checked_mul(b).ok_or("integer overflow in ERB")?,
                b'/' => {
                    if b == 0 {
                        return Err("division by zero in ERB".into());
                    }
                    a.checked_div(b).ok_or("integer overflow in ERB")?
                }
                b'%' => {
                    if b == 0 {
                        return Err("modulo by zero in ERB".into());
                    }
                    a.checked_rem(b).ok_or("integer overflow in ERB")?
                }
                _ => unreachable!(),
            });
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<ErbVal> {
        self.skip_ws();
        if self.peek() == Some(b'-') {
            self.pos += 1;
            let v = self.parse_unary()?;
            return Ok(ErbVal::Int(
                v.as_int()?
                    .checked_neg()
                    .ok_or("integer overflow in ERB")?,
            ));
        }
        if self.peek() == Some(b'+') {
            self.pos += 1;
            return self.parse_unary();
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<ErbVal> {
        let mut val = self.parse_atom()?;
        loop {
            self.skip_ws();
            if !self.starts_with(".") {
                break;
            }
            self.pos += 1;
            let method = self.parse_ident()?;
            match method {
                "to_i" => val = ErbVal::Int(val.as_int()?),
                "to_s" => val = ErbVal::Str(val.render()),
                other => return Err(format!("unsupported ERB method .{other}").into()),
            }
        }
        Ok(val)
    }

    fn parse_atom(&mut self) -> Result<ErbVal> {
        self.skip_ws();
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                let v = self.parse_expr()?;
                if !self.eat(")") {
                    return Err("unclosed '(' in ERB expression".into());
                }
                Ok(v)
            }
            Some(b'"' | b'\'') => Ok(ErbVal::Str(self.parse_string()?)),
            Some(b'0'..=b'9') => {
                let start = self.pos;
                while self
                    .peek()
                    .is_some_and(|b| b.is_ascii_digit() || b == b'_')
                {
                    self.pos += 1;
                }
                let digits: String = std::str::from_utf8(&self.bytes[start..self.pos])?
                    .chars()
                    .filter(|&c| c != '_')
                    .collect();
                Ok(ErbVal::Int(digits.parse()?))
            }
            Some(b'A'..=b'Z' | b'a'..=b'z' | b'_') => {
                let ident = self.parse_ident()?;
                match ident {
                    "ENV" => self.parse_env(),
                    "nil" => Ok(ErbVal::Nil),
                    "true" => Ok(ErbVal::Bool(true)),
                    "false" => Ok(ErbVal::Bool(false)),
                    other => Err(format!("unsupported ERB identifier: {other}").into()),
                }
            }
            _ => Err(format!(
                "unexpected token in ERB: {:?}",
                std::str::from_utf8(&self.bytes[self.pos..]).unwrap_or("")
            )
            .into()),
        }
    }

    fn parse_env(&mut self) -> Result<ErbVal> {
        self.skip_ws();
        if self.peek() == Some(b'[') {
            self.pos += 1;
            let key = self.parse_expr()?.render();
            if !self.eat("]") {
                return Err("unclosed ENV[...] in ERB".into());
            }
            return Ok(match env::var(&key) {
                Ok(v) => ErbVal::Str(v),
                Err(_) => ErbVal::Nil,
            });
        }
        if self.eat(".fetch") {
            let has_parens = self.eat("(");
            let key = self.parse_expr()?.render();
            let mut default = None;
            if self.eat(",") {
                default = Some(self.parse_expr()?);
            }
            if has_parens && !self.eat(")") {
                return Err("unclosed ENV.fetch(...) in ERB".into());
            }
            if default.is_none() && self.eat("{") {
                default = Some(self.parse_expr()?);
                if !self.eat("}") {
                    return Err("unclosed ENV.fetch block in ERB".into());
                }
            }
            return match env::var(&key) {
                Ok(v) => Ok(ErbVal::Str(v)),
                Err(_) => match default {
                    Some(d) => Ok(d),
                    None => Err(format!("key not found: \"{key}\"").into()),
                },
            };
        }
        Err("unsupported ENV operation in ERB".into())
    }

    fn parse_string(&mut self) -> Result<String> {
        let quote = self.bytes[self.pos];
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == quote {
                return Ok(out);
            }
            if b == b'\\' && self.pos < self.bytes.len() {
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match (quote, esc) {
                    (b'"', b'n') => out.push('\n'),
                    (b'"', b'r') => out.push('\r'),
                    (b'"', b't') => out.push('\t'),
                    (_, b'\\') => out.push('\\'),
                    (q, c) if q == c => out.push(c as char),
                    (_, c) => {
                        out.push('\\');
                        out.push(c as char);
                    }
                }
            } else {
                let start = self.pos - 1;
                while self.pos < self.bytes.len()
                    && (self.bytes[self.pos] & 0b1100_0000) == 0b1000_0000
                {
                    self.pos += 1;
                }
                out.push_str(std::str::from_utf8(&self.bytes[start..self.pos])?);
            }
        }
        Err("unterminated string in ERB".into())
    }

    fn parse_ident(&mut self) -> Result<&'a str> {
        self.skip_ws();
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.pos += 1;
        }
        if self.pos == start {
            return Err("expected identifier in ERB".into());
        }
        Ok(std::str::from_utf8(&self.bytes[start..self.pos])?)
    }
}

pub(crate) fn render_erb(template: &str) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(idx) = rest.find("<%") {
        let before = &rest[..idx];
        let after_open = &rest[idx + 2..];
        let Some(end) = after_open.find("%>") else {
            return Err("unclosed ERB tag".into());
        };
        let mut inner = &after_open[..end];
        let mut after_close = &after_open[end + 2..];
        let trim_right = inner.ends_with('-');
        if trim_right {
            inner = &inner[..inner.len() - 1];
        }
        if let Some(comment) = inner.strip_prefix('#') {
            let _ = comment;
            out.push_str(before);
        } else if let Some(expr) = inner.strip_prefix('=') {
            out.push_str(before);
            let mut parser = ErbParser::new(expr.trim());
            let val = parser.parse_expr()?;
            parser.skip_ws();
            if parser.pos != parser.bytes.len() {
                return Err(format!("trailing tokens in ERB expression: {}", expr.trim()).into());
            }
            out.push_str(&val.render());
        } else {
            return Err(format!("unsupported ERB tag: <%{inner}%>").into());
        }
        if trim_right {
            if let Some(stripped) = after_close.strip_prefix("\r\n") {
                after_close = stripped;
            } else if let Some(stripped) = after_close.strip_prefix('\n') {
                after_close = stripped;
            }
        }
        rest = after_close;
    }
    out.push_str(rest);
    Ok(out)
}

fn yaml_scalar_string(v: &YamlValue) -> Option<String> {
    match v {
        YamlValue::Str(s) | YamlValue::Symbol(s) => Some(s.clone()),
        YamlValue::Int(n) => Some(n.to_string()),
        YamlValue::Float(f) => Some(f.to_string()),
        YamlValue::Bool(b) => Some(b.to_string()),
        YamlValue::Nil => None,
        _ => None,
    }
}

fn yaml_entry_mut<'a>(map: &'a mut YamlValue, key: &str) -> Result<&'a mut YamlValue> {
    let entries = match map {
        YamlValue::Hash(e) | YamlValue::HashWithIndifferentAccess(e) => e,
        _ => return Err("expected YAML mapping in security.yml".into()),
    };
    let needle = YamlValue::Str(key.into());
    if let Some(idx) = entries.iter().position(|(k, _)| k == &needle) {
        return Ok(&mut entries[idx].1);
    }
    Err(format!("missing key '{key}' in security.yml").into())
}

fn yaml_set_entry(map: &mut YamlValue, key: &str, value: YamlValue) -> Result<()> {
    let entries = match map {
        YamlValue::Hash(e) | YamlValue::HashWithIndifferentAccess(e) => e,
        _ => return Err("expected YAML mapping in security.yml".into()),
    };
    let needle = YamlValue::Str(key.into());
    if let Some(idx) = entries.iter().position(|(k, _)| k == &needle) {
        entries[idx].1 = value;
    } else {
        entries.push((needle, value));
    }
    Ok(())
}

fn sha1_hex(text: &str) -> String {
    let digest = Sha1::digest(text.as_bytes());
    let mut out = String::with_capacity(40);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn ensure_security_key(path: &Path, environment: &str) -> Result<String> {
    let raw = fs::read_to_string(path)?;
    let mut config = yaml::decode(&raw).map_err(|e| format!("unable to read security.yml: {e}"))?;
    let section = yaml_entry_mut(&mut config, environment)?;
    let needs_key = match section.get("encryption_key").and_then(yaml_scalar_string) {
        Some(k) => k.chars().count() < 20,
        None => true,
    };
    if !needs_key {
        return Ok(raw);
    }
    let key = random_hex(64);
    yaml_set_entry(section, "encryption_key", YamlValue::Str(key))?;
    let encoded = yaml::encode(&config);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!("security.{}.tmp", random_hex(12)));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let write_res = (|| -> io::Result<()> {
        f.write_all(encoded.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res?;
    Ok(encoded)
}

fn security_key_hashes(raw: &str, environment: &str) -> Result<Vec<String>> {
    let rendered = render_erb(raw)?;
    let config =
        yaml::decode(&rendered).map_err(|e| format!("unable to read security.yml: {e}"))?;
    let section = config
        .get(environment)
        .ok_or_else(|| format!("missing {environment} in config/security.yml"))?;
    let current = section
        .get("encryption_key")
        .and_then(yaml_scalar_string)
        .filter(|s| !s.is_empty())
        .ok_or("encryption key required, see config/security.yml")?;
    if current.chars().count() < 20 {
        return Err("encryption key is too short, see config/security.yml".into());
    }
    let mut keys = vec![current];
    if let Some(prev) = section.get("previous_encryption_keys") {
        match prev {
            YamlValue::Array(items) => {
                for item in items {
                    if let Some(s) = yaml_scalar_string(item) {
                        keys.push(s);
                    }
                }
            }
            other => {
                if let Some(s) = yaml_scalar_string(other) {
                    keys.push(s);
                }
            }
        }
    }
    Ok(keys.iter().map(|k| sha1_hex(k)).collect())
}

pub fn generate_security_key() -> Result<()> {
    let path = fs::canonicalize("config/security.yml")?;
    let lock = fs::File::open(&path)?;
    lock.lock()?;
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    ensure_security_key(&path, &environment)?;
    Ok(())
}

pub fn keys() -> Result<Vec<String>> {
    let path = fs::canonicalize("config/security.yml")?;
    let lock = fs::File::open(&path)?;
    lock.lock()?;
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    let raw = ensure_security_key(&path, &environment)?;
    security_key_hashes(&raw, &environment)
}

pub(crate) fn config_with_erb(name: &str) -> Result<serde_json::Value> {
    let path = format!("config/{name}.yml");
    let raw = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(serde_json::Value::Null),
        Err(e) => return Err(e.into()),
    };
    let rendered = render_erb(&raw)?;
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    Ok(yaml::decode(&rendered)?.as_json()?[&environment].take())
}

async fn environment(pool: &PgPool, url: &str, reset: bool) -> Result<()> {
    let hashes = keys()?;
    let old = canvas_db::settings::get(pool, "encryption_key_hash").await?;
    if !old.as_ref().is_some_and(|h| hashes.contains(h)) {
        if old.is_some() && !reset {
            return Err("encryption key is incorrect".into());
        }
        set_setting(pool, url, "encryption_key_hash", &hashes[0]).await?;
    }
    if env::var_os("RAILS_HOST_WITH_PORT").is_none()
        && !config_with_erb("domain")?["domain"].is_string()
    {
        return Err("Please configure domain.yml".into());
    }
    Ok(())
}

async fn accounts(pool: &PgPool) -> Result<()> {
    for (name, key) in [
        ("Default Account", "default_account_id"),
        ("Site Admin", "site_admin_account_id"),
    ] {
        let sql = include_str!("../../migrate/sql/default_account.sql")
            .replace("@setting", key)
            .replace("@name", name);
        sqlx::raw_sql(&sql).execute(pool).await?;
    }
    Ok(())
}

async fn notifications(pool: &PgPool) -> Result<()> {
    let raw = fs::read_to_string("app/messages/notification_types.yml")?;
    let rendered = render_erb(&raw)?;
    let parsed = yaml::decode(&rendered)
        .map_err(|e| format!("invalid notification types: {e}"))?
        .as_json()?;
    let categories = parsed.as_array().ok_or("invalid notification types")?;
    for group in categories {
        let category = group["category"].as_str().ok_or("missing category")?;
        for item in group["notifications"]
            .as_array()
            .ok_or("missing notifications")?
        {
            print!(".");
            let _ = io::stdout().flush();
            let name = item["name"].as_str().ok_or("missing notification name")?;
            let delay = item["delay_for"].as_i64();
            type Existing = (i64, Option<String>, Option<i32>, Option<bool>);
            let row: Option<Existing> = sqlx::query_as(
                "SELECT id, category, delay_for, priority FROM notifications WHERE name=$1 ORDER BY id LIMIT 1")
                .bind(name).fetch_optional(pool).await?;
            if let Some((id, cat, old, priority)) = row {
                if cat.as_deref() != Some(category)
                    || old.map(i64::from) != delay
                    || priority != Some(false)
                {
                    sqlx::query("UPDATE notifications SET category=$1,delay_for=$2,priority=false,updated_at=now() WHERE id=$3")
                        .bind(category).bind(delay).bind(id).execute(pool).await?;
                }
            } else {
                sqlx::query("INSERT INTO notifications(name,subject,category,delay_for,priority,created_at,updated_at)
                             VALUES ($1,'No Subject',$2,$3,false,now(),now())")
                    .bind(name).bind(category).bind(delay).execute(pool).await?;
            }
        }
    }
    println!("\nNotifications Loaded");
    Ok(())
}

// Acronyms from config/initializers/inflections.rb.
const ACRONYMS: &[&str] = &[
    "GraphQL", "IMS", "BLTI", "CSV", "OAuth", "OAuth2", "LLM", "PKCE",
];

fn lookup_acronym(word: &str) -> Option<&'static str> {
    ACRONYMS.iter().copied().find(|a| a.eq_ignore_ascii_case(word))
}

/// ActiveSupport::Inflector#titleize with Canvas's configured acronyms.
fn titleize(input: &str) -> String {
    // 1. underscore: "::" -> "/", split camelCase, "-" -> "_", lowercase.
    let mut underscored = String::with_capacity(input.len() + 8);
    let replaced = input.replace("::", "/");
    let chars: Vec<char> = replaced.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '-' {
            underscored.push('_');
            continue;
        }
        if i > 0 && c.is_ascii_uppercase() {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_is_lower)
            {
                underscored.push('_');
            }
        }
        underscored.push(c.to_ascii_lowercase());
    }

    // 2. humanize: strip leading underscores, strip trailing "_id", replace "_" with " ",
    //    preserve acronyms, capitalize initial letter.
    let mut human = underscored.trim_start_matches('_');
    if let Some(stripped) = human.strip_suffix("_id") {
        human = stripped;
    }
    let mut humanized = String::with_capacity(human.len());
    for (i, part) in human.split('_').enumerate() {
        if i > 0 {
            humanized.push(' ');
        }
        if let Some(acr) = lookup_acronym(part) {
            humanized.push_str(acr);
        } else {
            humanized.push_str(part);
        }
    }

    // 3. titleize: capitalize ASCII lowercase letters at word boundaries not preceded by \w['’`()].
    let hchars: Vec<char> = humanized.chars().collect();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(humanized.len());
    for (i, &c) in hchars.iter().enumerate() {
        let at_word_start = c.is_ascii_lowercase() && (i == 0 || !is_word(hchars[i - 1]));
        let after_contraction = i >= 2
            && matches!(hchars[i - 1], '\'' | '\u{2019}' | '`' | '(' | ')')
            && is_word(hchars[i - 2]);
        if at_word_start && !after_contraction {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn evaluate_templates_in(dir: &Path, names: &[String]) -> Result<Vec<String>> {
    let mut templates = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let Some(s) = name.to_str() else { continue };
        if !s.starts_with('.') && s.ends_with(".erb") {
            templates.push(s.to_owned());
        }
    }
    templates.sort();

    let name_set: HashSet<&str> = names.iter().map(String::as_str).collect();
    let mut lines = Vec::new();
    for file in &templates {
        let key = file.split('.').next().unwrap_or("");
        if key.starts_with('_') {
            continue;
        }
        let titled = titleize(key).replace("Sms", "SMS");
        if !name_set.contains(titled.as_str()) {
            lines.push(format!("No notification found in db for {key}"));
        }
    }
    for name in names {
        let prefix: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_whitespace() { '_' } else { c })
            .collect();
        let has_file = templates.iter().any(|file| {
            file.strip_prefix(&prefix)
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|rest| rest.ends_with(".erb"))
        });
        if !has_file {
            lines.push(format!("No notification files found for {name}"));
        }
    }
    Ok(lines)
}

async fn evaluate(pool: &PgPool) -> Result<()> {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM notifications ORDER BY id")
        .fetch_all(pool)
        .await?;
    for line in evaluate_templates_in(Path::new("app/messages"), &names)? {
        println!("{line}");
    }
    Ok(())
}

pub async fn run(pool: &PgPool, url: &str, task: &str) -> Result<()> {
    match task {
        "ci:discard_past_quiz_event_partitions" => {
            return setting(url, "quiz_events_partitions_keep_months", "0");
        }
        "db:create_default_accounts" => return accounts(pool).await,
        _ => {}
    }
    environment(pool, url, task == "db:reset_encryption_key_hash").await?;
    let initial = task == "db:load_initial_data";
    let test = env::var("RAILS_ENV").as_deref() == Ok("test");
    if initial {
        accounts(pool).await?;
    }
    if initial || task == "db:configure_admin" {
        crate::admin::configure(pool, test).await?;
    }
    if initial || task == "db:configure_account_name" {
        let name = env::var("CANVAS_LMS_ACCOUNT_NAME").unwrap_or_default();
        if !name.is_empty() {
            sqlx::query(
                "UPDATE accounts SET name=$1,updated_at=now() WHERE name IS DISTINCT FROM $1
                     AND id=(SELECT value::bigint FROM settings WHERE name='default_account_id')",
            )
            .bind(name)
            .execute(pool)
            .await?;
        } else if !test {
            return Err("Set CANVAS_LMS_ACCOUNT_NAME".into());
        }
    }
    if initial || task == "db:configure_statistics_collection" {
        let value = env::var("CANVAS_LMS_STATS_COLLECTION").unwrap_or_default();
        if value.is_empty() && !test {
            return Err("Set CANVAS_LMS_STATS_COLLECTION to opt_in, anonymized or opt_out".into());
        }
        let mode = if value.is_empty() { "opt_out" } else { &value };
        if !matches!(mode, "opt_in" | "opt_out" | "anonymized") {
            return Err("invalid usage statistics mode".into());
        }
        setting(url, "usage_statistics_collection", mode)?;
        crate::counts::report(pool, url, mode).await?;
    }
    let task = if initial { "db:generate_data" } else { task };
    if matches!(task, "db:configure_default_settings" | "db:generate_data") {
        setting(url, "support_multiple_account_types", "false")?;
        setting(url, "show_opensource_linkback", "true")?;
    }
    if matches!(task, "db:load_notifications" | "db:generate_data") {
        notifications(pool).await?;
    }
    if matches!(
        task,
        "db:evaluate_notification_templates" | "db:generate_data"
    ) {
        evaluate(pool).await?;
    }
    if initial {
        println!("\nInitial data loaded");
    }
    Ok(())
}

// The legacy task destroys attachments before it examines the development
// adapter. It has no PostgreSQL database reset implementation.
pub async fn nuke(pool: &PgPool) -> Result<()> {
    use canvas_db::files_store::{soft_delete_attachment, touch_context};
    let attachments: Vec<(i64, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT id,context_type,context_id FROM attachments ORDER BY id")
            .fetch_all(pool)
            .await?;
    for (id, kind, context) in attachments {
        let now = sqlx::query_scalar("SELECT now() AT TIME ZONE 'UTC'")
            .fetch_one(pool)
            .await?;
        sqlx::query(
            "UPDATE content_tags SET workflow_state='deleted',updated_at=$1
          WHERE workflow_state <> 'deleted' AND ((content_type='Attachment' AND content_id=$2)
          OR (context_type='Attachment' AND context_id=$2))",
        )
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
        sqlx::query("UPDATE media_objects SET attachment_id=NULL,updated_at=$1 WHERE attachment_id=$2")
            .bind(now).bind(id).execute(pool).await?;
        sqlx::query("UPDATE lti_assets SET workflow_state='deleted',updated_at=now() WHERE attachment_id=$1")
            .bind(id)
            .execute(pool)
            .await?;
        sqlx::query("UPDATE users u SET avatar_image_url=NULL FROM attachments a
             WHERE a.id=$1 AND a.context_type='User' AND a.context_id=u.id AND u.avatar_image_url LIKE '%'||a.uuid||'%'")
            .bind(id).execute(pool).await?;
        sqlx::query("DELETE FROM submission_draft_attachments WHERE attachment_id=$1")
            .bind(id)
            .execute(pool)
            .await?;
        soft_delete_attachment(pool, id, now).await?;
        if let (Some(kind), Some(context)) = (kind, context) {
            touch_context(pool, &kind, context, now).await?;
        }
    }
    Err("Attachments processed. PostgreSQL does not support the legacy SQLite reset.".into())
}

// canvas-migrate owns the migration catalog and installer. Its test
// installer prints the two completion messages without the per-template
// progress and diagnostics of the top-level task.
pub async fn initial(pool: &PgPool, url: &str, environment: &str) -> Result<()> {
    let mut command =
        Command::new(env::var_os("CANVAS_MIGRATE").unwrap_or_else(|| "canvas-migrate".into()));
    command
        .args([environment, "initial_setup"])
        .env("DATABASE_URL", url);
    if environment != "test" {
        if !command.status()?.success() {
            return Err("initial setup failed".into());
        }
        return Ok(());
    }
    let output = command.stderr(Stdio::inherit()).output()?;
    let text = String::from_utf8(output.stdout)?;
    if !output.status.success() {
        print!("{text}");
        return Err("initial setup failed".into());
    }
    let mut shard = canvas_db::shards::default_shard_id(pool).await?;
    if shard == 0 {
        shard = sqlx::query_scalar(
            r#"INSERT INTO switchman_shards("default",created_at,updated_at)
                                      VALUES(true,now(),now()) RETURNING id"#,
        )
        .fetch_one(pool)
        .await?;
    }
    println!("{shard}: {environment}:public");
    let prefix = text
        .strip_suffix("Notifications Loaded\n\nInitial data loaded\n")
        .unwrap_or(&text);
    print!("{prefix}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(pool)
        .await?;
    println!("{}\nNotifications Loaded", ".".repeat(count as usize));
    evaluate(pool).await?;
    println!("\nInitial data loaded");
    Ok(())
}

// The shard selector is the only reachable part of db:create_user.
// Canvas::DisableActivateBang raises before any user fields are read.
pub async fn create_user(pool: &PgPool) -> Result<()> {
    use std::io::{self, Write};
    let shards: Vec<String> =
        sqlx::query_scalar("SELECT coalesce(name,'public') FROM switchman_shards ORDER BY id")
            .fetch_all(pool)
            .await?;
    let default = shards.first().ok_or("No shards available")?;
    for (i, name) in shards.iter().enumerate() {
        println!("{}. {name}", i + 1);
    }
    print!("({default}) Select a Shard: |{default}| ");
    loop {
        io::stdout().flush()?;
        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 {
            return Err(
                "rake aborted!\nEOFError: The input stream is exhausted. (EOFError)".into(),
            );
        }
        let choice = input.trim();
        if choice.is_empty()
            || shards.iter().any(|s| s == choice)
            || choice
                .parse::<usize>()
                .is_ok_and(|n| (1..=shards.len()).contains(&n))
        {
            return Err("rake aborted!\nNotImplementedError: NotImplementedError (NotImplementedError)\nCanvas::DisableActivateBang#activate!".into());
        }
        let choices = (1..=shards.len())
            .map(|i| i.to_string())
            .chain(shards.iter().cloned())
            .collect::<Vec<_>>();
        print!("You must choose one of [{}].\n?  ", choices.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erb_evaluates_arithmetic_and_comments() {
        let out = render_erb("delay_for: <%= 15*60 %>\n# <%# ignore %>\nother: <%= (2 + 3) * 60 %>\n").unwrap();
        assert_eq!(out, "delay_for: 900\n# \nother: 300\n");
    }

    #[test]
    fn erb_evaluates_env_and_fallbacks() {
        let out = render_erb(r#"<%= ENV["__CANVAS_UNSET_VAR__"] || "fallback" %> <%= ENV.fetch("__CANVAS_UNSET_VAR__", "1") %>"#).unwrap();
        assert_eq!(out, "fallback 1");
        assert!(render_erb(r#"<%= ENV.fetch("__CANVAS_UNSET_VAR__") %>"#).is_err());
        assert!(render_erb("<% system('true') %>").is_err());
    }

    #[test]
    fn security_key_generation_and_hashing() {
        let dir = env::temp_dir().join(format!("canvas-cli-sec-{}", random_hex(8)));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("security.yml");
        fs::write(
            &file,
            "production:\n  encryption_key: 12345\ntest:\n  encryption_key: 12345\n  previous_encryption_keys:\n    - 0610afc39c93010e4e6f41b8898ddd131a3ddcaf\n",
        )
        .unwrap();
        let updated = ensure_security_key(&file, "test").unwrap();
        let decoded = yaml::decode(&updated).unwrap();
        assert_eq!(
            decoded.get("production").unwrap().get("encryption_key"),
            Some(&YamlValue::Int(12345))
        );
        let generated = decoded
            .get("test")
            .unwrap()
            .get("encryption_key")
            .and_then(yaml_scalar_string)
            .unwrap();
        assert_eq!(generated.len(), 128);
        let hashes = security_key_hashes(&updated, "test").unwrap();
        assert_eq!(hashes.len(), 2);
        assert_eq!(hashes[0], sha1_hex(&generated));
        assert_eq!(hashes[1], sha1_hex("0610afc39c93010e4e6f41b8898ddd131a3ddcaf"));
        // Repeat run does not regenerate
        let second = ensure_security_key(&file, "test").unwrap();
        assert_eq!(second, updated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn titleize_matches_activesupport_inflections() {
        assert_eq!(titleize("confirm_sms_communication_channel").replace("Sms", "SMS"), "Confirm SMS Communication Channel");
        assert_eq!(titleize("2fa"), "2fa");
        assert_eq!(titleize("dsr_request"), "Dsr Request");
        assert_eq!(titleize("assignment_due_date_changed"), "Assignment Due Date Changed");
        assert_eq!(titleize("graphql_query"), "GraphQL Query");
        assert_eq!(titleize("oauth2_token"), "OAuth2 Token");
        assert_eq!(titleize("user_id"), "User");
        assert_eq!(titleize("csv_export"), "CSV Export");
    }

    #[test]
    fn evaluate_templates_checks_both_directions() {
        let dir = env::temp_dir().join(format!("canvas-cli-tpl-{}", random_hex(8)));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("_header.email.html.erb"), "").unwrap();
        fs::write(dir.join("alert.email.html.erb"), "").unwrap();
        fs::write(dir.join("2fa.sms.erb"), "").unwrap();
        fs::write(dir.join("missing_in_db.email.html.erb"), "").unwrap();
        fs::write(dir.join("only_single_dot.erb"), "").unwrap();
        let names = vec!["Alert".to_string(), "Only Single Dot".to_string(), "No Files Here".to_string()];
        let lines = evaluate_templates_in(&dir, &names).unwrap();
        assert_eq!(
            lines,
            vec![
                "No notification found in db for 2fa",
                "No notification found in db for missing_in_db",
                "No notification files found for Only Single Dot",
                "No notification files found for No Files Here",
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
