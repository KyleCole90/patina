//! `WimbaConference#send_request`: plain-HTTP `Net::HTTP` GETs to the
//! plugin's server inside `Canvas.timeout_protection("wimba")`, signed in by
//! the Horizon cookie an `Init` call sets. Rails gets `nil` for anything but
//! a 2xx answer whose first line starts with status `100`.

use canvas_db::groups_collab_store as gdb;

use crate::api::Fallback;
use crate::api::params::cgi_escape;
use crate::canvas_http;

/// The enabled plugin's settings (`config`).
struct Config {
    domain: String,
    user: String,
    password: String,
}

pub(super) struct Wimba {
    clock: crate::ctx::Clock,
    config: Option<Config>,
    /// `@auth_cookie`, kept for the conference object's later calls.
    cookie: std::sync::Mutex<Option<String>>,
}

impl Wimba {
    pub(super) async fn load(ctx: &crate::ctx::Ctx) -> Result<Wimba, Fallback> {
        let pool = ctx.app.db.default_pool();
        let keys = &ctx.app.encryption_keys;
        let row = gdb::enabled_conference_plugins(pool, keys).await?.into_iter().find(|r| r.name == "wimba");
        let config = row.map(|r| {
            let s = r.settings.as_deref();
            let get = |k: &str| super::collab_conf_html::yaml_get_str_pub(s, k).unwrap_or_default();
            Config {
                domain: get("domain"),
                user: get("user"),
                password: gdb::plugin_secret(&r, keys).flatten().unwrap_or_default(),
            }
        });
        Ok(Wimba { clock: ctx.clock, config, cookie: Default::default() })
    }

    /// `send_request(action, opts)`: the answer's body, or `None` where
    /// Rails gets `nil`.
    pub(super) async fn send_request(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        opts: &[(&str, &str)],
    ) -> Result<Option<String>, Fallback> {
        // `config[:domain]` on a nil config raises inside the rescue: nil
        let Some(cfg) = self.config.as_ref().filter(|c| !c.domain.is_empty()) else { return Ok(None) };
        let (host, user, password) = (cfg.domain.clone(), cfg.user.clone(), cfg.password.clone());
        let (url, cookie) = if action == "Init" {
            let creds = [
                ("AuthType", "AuthCookieHandler"),
                ("AuthName", "Horizon"),
                ("credential_0", user.as_str()),
                ("credential_1", password.as_str()),
            ];
            (craft_api_url(&host, "NoOp", &creds), None)
        } else {
            // `init_session or return nil`
            if self.cookie().is_none() && Box::pin(self.send_request(pool, test_mode, "Init", &[])).await?.is_none() {
                return Ok(None);
            }
            (craft_api_url(&host, action, opts), self.cookie())
        };
        let answer = canvas_http::timeout_protection(pool, "wimba", test_mode, self.clock, exchange(host, url, cookie)).await?;
        let Some((res, cookie)) = answer else { return Ok(None) };
        if cookie.is_some() {
            *self.cookie.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = cookie;
        }
        Ok(res)
    }

    fn cookie(&self) -> Option<String> {
        self.cookie.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// `conference_status`: whether the room has users and isn't locked.
    pub(super) async fn conference_status(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        conference_id: i64,
    ) -> Result<bool, Fallback> {
        let target = wimba_id(&conference_uuid(pool, conference_id).await?);
        let mut active = false;
        if let Some(res) = self.send_request(pool, test_mode, "statusClass", &[("target", &target)]).await? {
            for line in res.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line).trim();
                let (key, value) = line.split_once('=').map_or((line, None), |(k, v)| (k, Some(v)));
                let value = value.map_or(0, crate::api::paginate::ruby_to_i);
                match key {
                    "num_users" if value <= 0 => return Ok(false),
                    "roomlock" if value == 1 => return Ok(false),
                    "num_users" | "roomlock" => active = true,
                    _ => {}
                }
            }
        }
        Ok(active)
    }
}

impl Wimba {
    /// `touch_user(user)`: `modifyUser`, else `createUser`.
    pub(super) async fn touch_user(&self, pool: &canvas_db::PgPool, test_mode: bool, user: &WimbaUser) -> Result<bool, Fallback> {
        let target = wimba_id(&user.uuid);
        let opts = [("target", target.as_str()), ("password_type", "A"), ("first_name", &user.first_name), ("last_name", &user.last_name)];
        if self.send_request(pool, test_mode, "modifyUser", &opts).await?.is_some() {
            return Ok(true);
        }
        Ok(self.send_request(pool, test_mode, "createUser", &opts).await?.is_some())
    }

    /// `add_user_to_conference(user, role)`.
    pub(super) async fn add_user_to_conference(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        room: &str,
        user: &WimbaUser,
        role_id: &str,
    ) -> Result<bool, Fallback> {
        if !self.touch_user(pool, test_mode, user).await? {
            return Ok(false);
        }
        let opts = [("target", room), ("user_id", &wimba_id(&user.uuid)), ("role_id", role_id)];
        Ok(self.send_request(pool, test_mode, "createRole", &opts).await?.is_some())
    }

    /// `get_auth_token(user)`: the `authToken=` line's value.
    pub(super) async fn auth_token(&self, pool: &canvas_db::PgPool, test_mode: bool, user: &WimbaUser) -> Result<Option<String>, Fallback> {
        let target = wimba_id(&user.uuid);
        let nickname: String = user.name.chars().filter(char::is_ascii_alphanumeric).collect();
        let Some(res) = self.send_request(pool, test_mode, "getAuthToken", &[("target", &target), ("nickname", &nickname)]).await? else {
            return Ok(None);
        };
        Ok(res.split('\n').find(|l| l.starts_with("authToken")).map(|l| {
            let value = l.split_once('=').map_or(l, |(_, v)| v);
            value.strip_suffix('\r').unwrap_or(value).to_string()
        }))
    }

    /// `archive_external_url(user, url_id)`: the room's archives as
    /// `{id, name}` hashes, the single one with a launch `url`.
    pub(super) async fn archive_urls(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        room: &str,
        url_id: Option<Option<&str>>,
        user: &WimbaUser,
    ) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, Fallback> {
        use serde_json::{Map, Value};
        let opts = [("filter00", "archive_of"), ("filter00value", room), ("attribute", "longname")];
        let Some(res) = self.send_request(pool, test_mode, "listClass", &opts).await? else { return Ok(vec![]) };
        let body = res.strip_prefix("100 OK\n").unwrap_or(&res);
        let mut urls: Vec<Map<String, Value>> = Vec::new();
        for record in split_records(body) {
            let mut data: Vec<(String, Option<String>)> = Vec::new();
            for line in ruby_lines(record) {
                // `key, val = line.split("=", 2)`; an empty line has no key to `to_sym`
                if line.is_empty() {
                    return Err(Fallback::raised("NoMethodError", "undefined method 'to_sym' for nil".into()));
                }
                let (k, v) = line.split_once('=').map_or((line, None), |(k, v)| (k, Some(v.to_string())));
                match data.iter_mut().find(|(key, _)| key == k) {
                    Some(e) => e.1 = v,
                    None => data.push((k.to_string(), v)),
                }
            }
            let get = |k: &str| data.iter().find(|(key, _)| key == k).and_then(|(_, v)| v.clone());
            let (Some(longname), Some(class_id)) = (get("longname"), get("class_id")) else {
                tracing::error!("wimba error reading archive list");
                break;
            };
            // the pattern wants a four-digit year that `%y` can't parse
            if let Some(date) = archive_date(&longname) {
                return Err(Fallback::raised(
                    "ArgumentError",
                    format!("invalid date or strptime format - '{date}' '%m/%d/%y %H:%M'"),
                ));
            }
            if url_id.is_none_or(|u| u == Some(class_id.as_str())) {
                let mut m = Map::new();
                m.insert("id".into(), Value::String(class_id));
                m.insert("name".into(), Value::String(longname));
                urls.push(m);
            }
        }
        if urls.len() == 1 && self.touch_user(pool, test_mode, user).await? {
            let id = urls[0]["id"].as_str().unwrap_or_default().to_string();
            let url = self.join_url(pool, test_mode, user, &id).await?;
            urls[0].insert("url".into(), url.map_or(Value::Null, Value::String));
        }
        Ok(urls)
    }

    /// `join_url(user, room_id)`.
    pub(super) async fn join_url(&self, pool: &canvas_db::PgPool, test_mode: bool, user: &WimbaUser, room: &str) -> Result<Option<String>, Fallback> {
        Ok(self.auth_token(pool, test_mode, user).await?.map(|token| {
            format!("http://{}/launcher.cgi.pl?hzA={}&room={}", self.server(), cgi_escape(&token), cgi_escape(room))
        }))
    }

    /// The configured server (`config[:domain]`).
    pub(super) fn server(&self) -> &str {
        self.config.as_ref().map_or("", |c| c.domain.as_str())
    }
}

/// What the Wimba calls send about a user.
pub(super) struct WimbaUser {
    pub uuid: String,
    pub name: String,
    pub first_name: String,
    pub last_name: String,
}

impl WimbaUser {
    pub(super) async fn load(pool: &canvas_db::PgPool, user: &canvas_db::users::Profile) -> Result<WimbaUser, Fallback> {
        // `User#first_name` / `#last_name`: parts of the sortable name
        let sortable = canvas_db::courses_rows::user_sortable_name(pool, user.id).await?;
        let (first, last, _) = canvas_serializers::user::name_parts(sortable.as_deref(), true);
        Ok(WimbaUser {
            uuid: user.uuid.clone().unwrap_or_default(),
            name: user.name.clone().unwrap_or_default(),
            first_name: first.unwrap_or_default(),
            last_name: last.unwrap_or_default(),
        })
    }
}

/// The conference's `uuid`; `wimba_id` raises on a nil one.
pub(super) async fn conference_uuid(pool: &canvas_db::PgPool, id: i64) -> Result<String, Fallback> {
    gdb::conference_uuid(pool, id)
        .await?
        .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'delete' for nil".into()))
}

/// `wimba_id(id)`: "IN" and the first 32 characters of the id without dashes.
pub(super) fn wimba_id(id: &str) -> String {
    let compact: String = id.chars().filter(|c| *c != '-').take(32).collect();
    format!("IN{compact}")
}

/// `craft_api_url(action, opts)`.
fn craft_api_url(domain: &str, action: &str, opts: &[(&str, &str)]) -> String {
    let mut query = format!("function={action}");
    for (k, v) in opts {
        query.push_str(&format!("&{}={}", cgi_escape(k), cgi_escape(v)));
    }
    format!("http://{domain}/admin/api/api.pl?{query}")
}

/// The `Net::HTTP.start` block: up to five GETs on one connection to the
/// configured host, following a redirect's path there and keeping any
/// Horizon cookie. The body when Rails returns it, and the new cookie.
async fn exchange(host: String, mut url: String, mut cookie: Option<String>) -> (Option<String>, Option<String>) {
    let mut new_cookie = None;
    let mut last = None;
    for _ in 0..5 {
        let headers: Vec<(&str, &str)> = cookie.as_deref().map(|c| vec![("Cookie", c)]).unwrap_or_default();
        // any error is rescued: nil
        let Ok(res) = canvas_http::service_request("GET", &url, &headers, &[]).await else { return (None, new_cookie) };
        if let Some(c) = res.header("set-cookie").and_then(horizon_cookie) {
            new_cookie = Some(c.clone());
            cookie = Some(c);
        }
        if (300..400).contains(&res.status) {
            // `URI.parse(res["location"])`, requested on the same connection
            let Some(location) = res.header("location") else { return (None, new_cookie) };
            url = format!("http://{host}{}", path_and_query(location));
            last = Some(res);
            continue;
        }
        last = Some(res);
        break;
    }
    let Some(res) = last.filter(|r| (200..300).contains(&r.status)) else { return (None, new_cookie) };
    let body = String::from_utf8_lossy(&res.body).into_owned();
    // `res.body.to_s.split("\n").first.split(" ", 2)`: an empty body raises
    let status = body.split('\n').next().filter(|_| !body.is_empty()).map(|l| l.split(' ').next().unwrap_or(""));
    (status.filter(|s| *s == "100").map(|_| body.clone()), new_cookie)
}

/// `res["Set-Cookie"] =~ /AuthCookieHandler_Horizon=.*;/`, then
/// `sub(/.*(AuthCookieHandler_Horizon=.*?);.*/, "\\1")`: the last cookie of
/// that name with a `;` after it (Net::HTTP joins the headers on one line).
fn horizon_cookie(header: &str) -> Option<String> {
    const NAME: &str = "AuthCookieHandler_Horizon=";
    let start = header.rmatch_indices(NAME).map(|(i, _)| i).find(|i| header[*i..].contains(';'))?;
    let end = start + header[start..].find(';')?;
    Some(header[start..end].to_string())
}

/// `uri.path` and `?uri.query` of a parsed location.
fn path_and_query(location: &str) -> String {
    let rest = location
        .strip_prefix("http://")
        .or_else(|| location.strip_prefix("https://"))
        .map(|r| r.find(['/', '?']).map_or("", |i| &r[i..]))
        .unwrap_or(location);
    let rest = rest.split('#').next().unwrap_or("");
    match rest.split_once('?') {
        Some((path, query)) => format!("{path}?{query}"),
        // `"#{uri.path}?#{uri.query}"` with a nil query
        None => format!("{rest}?"),
    }
}

/// `split(/\n=END RECORD\n?/)`, without Ruby's trailing empty fields.
fn split_records(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("\n=END RECORD") {
        out.push(&rest[..i]);
        rest = &rest[i + "\n=END RECORD".len()..];
        rest = rest.strip_prefix('\n').unwrap_or(rest);
    }
    out.push(rest);
    while out.last() == Some(&"") {
        out.pop();
    }
    out
}

/// `split("\n")`, without Ruby's trailing empty fields.
fn ruby_lines(s: &str) -> Vec<&str> {
    let mut out: Vec<&str> = s.split('\n').collect();
    while out.last() == Some(&"") {
        out.pop();
    }
    out
}

/// `longname.match(/ - (\d{2}\/\d{2}\/\d{4} \d{2}:\d{2})\z/)[1]`.
fn archive_date(longname: &str) -> Option<&str> {
    let tail = longname.get(longname.len().checked_sub(" - 00/00/0000 00:00".len())?..)?;
    let date = tail.strip_prefix(" - ")?;
    let shape = "dd/dd/dddd dd:dd";
    (date.len() == shape.len() && date.bytes().zip(shape.bytes()).all(|(c, p)| if p == b'd' { c.is_ascii_digit() } else { c == p }))
        .then_some(date)
}
