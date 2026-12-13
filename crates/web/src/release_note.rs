//! `ReleaseNote`: the DynamoDB single-table model (`app/models/release_note.rb`).
//!
//! | Type | PartitionKey | RangeKey |
//! |--|--|--|
//! | All ids | `all_notes` | `{created_at}|{id}` |
//! | Note release times | `{env}_release|{role}` | `{release_time}|{id}` |
//! | Release note | `{id}` | `info` |
//! | Translation | `{id}` | `lang|{code}` |
//!
//! `MultiCache` (the null store in tests) is not modeled: every call reads
//! DynamoDB, as Rails does on a cache miss.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::dynamodb::{Client, Rb};

/// The table and the client `ReleaseNote.ddb_client` builds.
pub(crate) struct Table {
    client: Client,
    name: String,
    now: DateTime<Utc>,
}

/// `ReleaseNote.settings`: `release_notes.yml` from the private tree
/// (`failsafe: "{}"`).
async fn settings(ctx: &Ctx) -> Yaml {
    let raw = crate::dynamic_settings::find(None)
        .tree("private")
        .fetch(Some(ctx.app.db.default_pool()), ctx.app.test_mode, "release_notes.yml", Some(Some("{}".into())))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "{}".into());
    yaml_rust2::YamlLoader::load_from_str(&raw).ok().and_then(|d| d.into_iter().next()).unwrap_or(Yaml::Null)
}

fn setting(s: &Yaml, key: &str) -> Option<String> {
    match &s[key] {
        Yaml::String(v) | Yaml::Real(v) => Some(v.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `ReleaseNote.enabled?`.
pub(crate) async fn enabled(ctx: &Ctx) -> bool {
    setting(&settings(ctx).await, "ddb_table_name").is_some()
}

impl Table {
    /// `ReleaseNote.ddb_client` with `ddb_table_name`
    /// (`CanvasDynamoDB::Database#prefixed_table_name`: nil is `""`).
    pub(crate) async fn load(ctx: &Ctx) -> Result<Table, Fallback> {
        let s = settings(ctx).await;
        let region = setting(&s, "ddb_region").unwrap_or_else(|| "us-east-1".into());
        let endpoint = setting(&s, "ddb_endpoint").unwrap_or_else(|| format!("https://dynamodb.{region}.amazonaws.com"));
        let creds = credentials(setting(&s, "vault_credential_path").as_deref(), ctx.app.test_mode)?;
        Ok(Table {
            client: Client { endpoint, region, creds },
            name: setting(&s, "ddb_table_name").unwrap_or_default(),
            now: ctx.clock.now(),
        })
    }

    async fn call(&self, op: &str, body: Value) -> Result<Value, Fallback> {
        self.client.call(op, &body, self.now).await
    }

    async fn query(&self, key_condition: &str, values: &[(&str, &str)], limit: Option<i64>, forward: bool, start: Option<Value>) -> Result<Value, Fallback> {
        let mut body = json!({
            "ExpressionAttributeValues": values.iter().map(|(k, v)| (k.to_string(), json!({ "S": v }))).collect::<Map<_, _>>(),
            "KeyConditionExpression": key_condition,
            "TableName": self.name,
        });
        if let Some(l) = limit {
            body["Limit"] = json!(l);
        }
        if !forward {
            body["ScanIndexForward"] = json!(false);
        }
        if let Some(s) = start {
            body["ExclusiveStartKey"] = s;
        }
        self.call("Query", body).await
    }

    async fn batch_write(&self, payload: Vec<Value>) -> Result<(), Fallback> {
        self.call("BatchWriteItem", json!({ "RequestItems": { &self.name: payload } })).await.map(drop)
    }
}

/// `Canvas::AwsCredentialProvider.new("release_notes_creds", vault_path).credentials`,
/// with the SDK's check that they're set.
fn credentials(vault_path: Option<&str>, test_mode: bool) -> Result<crate::aws_sigv4::Creds, Fallback> {
    let (key, secret, token) = match vault_path {
        Some(path) => crate::vault::aws_credentials(path, test_mode)?,
        None => {
            let Some(c) = crate::vault::credential("release_notes_creds", test_mode)? else {
                return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()));
            };
            let s = |k: &str| c[k].as_str().map(str::to_string);
            (s("aws_access_key_id"), s("aws_secret_access_key"), s("aws_security_token"))
        }
    };
    match (key.filter(|k| !k.is_empty()), secret.filter(|s| !s.is_empty())) {
        (Some(access_key_id), Some(secret_access_key)) => Ok(crate::aws_sigv4::Creds { access_key_id, secret_access_key, session_token: token }),
        _ => Err(Fallback::raised("Aws::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())),
    }
}

/// `Time.parse(value)`.
pub(crate) fn time_parse(v: &Rb, now: NaiveDateTime) -> Result<NaiveDateTime, Fallback> {
    let Rb::Str(s) = v else {
        return Err(Fallback::raised("TypeError", format!("no implicit conversion of {} into String", v.class())));
    };
    let utc = crate::time_parse::known_zone("UTC").ok_or_else(|| crate::page::error_pages::rust_bug("no UTC zone".into()))?;
    match crate::time_parse::zone_parse(&utc, s, now) {
        Ok(Some(t)) => Ok(t),
        Ok(None) => Err(Fallback::raised("ArgumentError", format!("no time information in {}", crate::api::params::ruby_str_inspect(s)))),
        Err(crate::time_parse::Invalid::Raised(m)) => Err(Fallback::raised("ArgumentError", m)),
        Err(e) => Err(e.into()),
    }
}

/// `Time#iso8601` / `as_json` (`time_precision` 0) of a UTC time.
pub(crate) fn iso(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `hash[:key]` on a translation (`nil` and arrays raise).
pub(crate) fn dig(translations: &Rb, key: &str) -> Result<Rb, Fallback> {
    match translations {
        Rb::Map(m) => Ok(m.iter().find(|(k, _)| k == key).map_or(Rb::Nil, |(_, v)| v.clone())),
        Rb::List(_) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Rb::Str(_) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        other => Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {}", other.class_for_message()))),
    }
}

impl Rb {
    /// The receiver as Ruby 3.4's NoMethodError names it.
    fn class_for_message(&self) -> String {
        match self {
            Rb::Nil | Rb::Bool(_) => self.class().to_string(),
            other => format!("an instance of {}", other.class()),
        }
    }
}

/// One `ReleaseNote`.
#[derive(Clone, Debug)]
pub(crate) struct Note {
    pub id: Rb,
    pub show_ats: Vec<(String, NaiveDateTime)>,
    pub target_roles: Rb,
    pub published: Rb,
    created_at: Option<NaiveDateTime>,
    /// `@langs`: a lang (a String, or what a malformed param made it) and
    /// its translations (`{title:, description:, url:}`, or nil).
    langs: Vec<(Rb, Rb)>,
    all_langs_loaded: bool,
    /// The values `*_was` reads: as loaded, before this request's changes.
    was: (Vec<(String, NaiveDateTime)>, Rb, Rb),
}

impl Note {
    /// `ReleaseNote.new`.
    pub(crate) fn new() -> Note {
        Note {
            id: Rb::Nil,
            show_ats: Vec::new(),
            target_roles: Rb::List(Vec::new()),
            published: Rb::Bool(false),
            created_at: None,
            langs: Vec::new(),
            all_langs_loaded: false,
            was: (Vec::new(), Rb::List(Vec::new()), Rb::Bool(false)),
        }
    }

    /// `ReleaseNote.new(ddb_item)`.
    fn from_item(item: &Map<String, Value>, now: NaiveDateTime) -> Result<Note, Fallback> {
        let get = |k: &str| item.get(k).map_or(Rb::Nil, Rb::from_attr);
        let show_ats = match get("ShowAts") {
            Rb::Map(m) => m.iter().map(|(k, v)| Ok((k.clone(), time_parse(v, now)?))).collect::<Result<Vec<_>, Fallback>>()?,
            other => return Err(Fallback::raised("NoMethodError", format!("undefined method 'transform_values' for {}", other.class_for_message()))),
        };
        let target_roles = get("TargetRoles");
        let published = get("Published");
        let created_at = Some(time_parse(&get("CreatedAt"), now)?);
        Ok(Note {
            id: get("Id"),
            was: (show_ats.clone(), target_roles.clone(), published.clone()),
            show_ats,
            target_roles,
            published,
            created_at,
            langs: Vec::new(),
            all_langs_loaded: false,
        })
    }

    fn id_s(&self) -> String {
        self.id.to_s()
    }

    pub(crate) fn show_at(&self, env: &str) -> Option<NaiveDateTime> {
        self.show_ats.iter().find(|(k, _)| k == env).map(|(_, t)| *t)
    }

    /// `set_show_at(env, time)`.
    pub(crate) fn set_show_at(&mut self, env: &str, time: NaiveDateTime) {
        match self.show_ats.iter_mut().find(|(k, _)| k == env) {
            Some(slot) => slot.1 = time,
            None => self.show_ats.push((env.to_string(), time)),
        }
    }

    /// `note[lang] = data`.
    pub(crate) fn set_lang(&mut self, lang: Rb, data: Rb) {
        match self.langs.iter_mut().find(|(k, _)| *k == lang) {
            Some(slot) => slot.1 = data,
            None => self.langs.push((lang, data)),
        }
    }

    /// `note[lang]` (`@langs[lang] ||= fetch_i18n(lang)`).
    async fn lang(&mut self, t: &Table, lang: Option<&str>) -> Result<Rb, Fallback> {
        let key = lang.map_or(Rb::Nil, |l| Rb::Str(l.into()));
        if let Some((_, v)) = self.langs.iter().find(|(k, _)| *k == key)
            && v.truthy()
        {
            return Ok(v.clone());
        }
        let sort = format!("lang|{}", lang.unwrap_or_default());
        let res = t.query("PartitionKey = :id AND RangeKey = :sort", &[(":id", &self.id_s()), (":sort", &sort)], None, true, None).await?;
        let found = match res["Items"].as_array().and_then(|i| i.first()).and_then(Value::as_object) {
            Some(item) => translation(item),
            None => Rb::Nil,
        };
        self.set_lang(key, found.clone());
        Ok(found)
    }

    /// `load_all_langs`.
    async fn load_all_langs(&mut self, t: &Table) -> Result<(), Fallback> {
        if self.all_langs_loaded {
            return Ok(());
        }
        let res = t.query("PartitionKey = :id AND begins_with(RangeKey, :sort)", &[(":id", &self.id_s()), (":sort", "lang|")], None, true, None).await?;
        for item in res["Items"].as_array().into_iter().flatten().filter_map(Value::as_object) {
            let range = item.get("RangeKey").map_or(Rb::Nil, Rb::from_attr);
            let Rb::Str(range) = range else {
                return Err(Fallback::raised("NoMethodError", format!("undefined method 'split' for {}", range.class_for_message())));
            };
            let lang = range.split('|').filter(|s| !s.is_empty()).nth(1).map_or(Rb::Nil, |l| Rb::Str(l.into()));
            if !self.langs.iter().any(|(k, v)| *k == lang && v.truthy()) {
                self.set_lang(lang, translation(item));
            }
        }
        self.all_langs_loaded = true;
        Ok(())
    }

    fn common(&self, id: &str, created_at: NaiveDateTime) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("Id".into(), json!({ "S": id }));
        m.insert("ShowAts".into(), json!({ "M": self.show_ats.iter().map(|(k, t)| (k.clone(), json!({ "S": iso(*t) }))).collect::<Map<_, _>>() }));
        m.insert("TargetRoles".into(), self.target_roles.to_attr());
        m.insert("Published".into(), self.published.to_attr());
        m.insert("CreatedAt".into(), json!({ "S": iso(created_at) }));
        m
    }

    /// `save`.
    pub(crate) async fn save(&mut self, t: &Table) -> Result<(), Fallback> {
        if !self.id.truthy() {
            self.id = Rb::Str(crate::page::layout::uuid_v4());
        }
        let created_at = *self.created_at.get_or_insert(t.now.naive_utc());
        let id = self.id_s();
        let common = self.common(&id, created_at);
        let put = |keys: Value, extra: &Map<String, Value>| {
            let mut item = keys.as_object().cloned().unwrap_or_default();
            item.extend(extra.clone());
            json!({ "PutRequest": { "Item": item } })
        };
        let key = |p: &str, r: &str| json!({ "PartitionKey": { "S": p }, "RangeKey": { "S": r } });
        let mut payload = vec![
            put(key(&id, "info"), &common),
            put(key("all_notes", &format!("{}|{id}", iso(created_at))), &common),
        ];
        for (lang, translations) in &self.langs {
            let mut item = key(&id, &format!("lang|{}", lang.to_s())).as_object().cloned().unwrap_or_default();
            item.insert("Title".into(), dig(translations, "title")?.to_attr());
            item.insert("Description".into(), dig(translations, "description")?.to_attr());
            item.insert("Url".into(), dig(translations, "url")?.to_attr());
            payload.push(json!({ "PutRequest": { "Item": item } }));
        }
        let current = if self.published.truthy() { product(&self.show_ats, &self.target_roles)? } else { Vec::new() };
        let old = if self.was.2.truthy() { product(&self.was.0, &self.was.1)? } else { Vec::new() };
        for ((env, time), role) in &current {
            payload.push(put(key(&format!("{env}_release|{}", role.to_s()), &format!("{}|{id}", iso(*time))), &common));
        }
        for v in &old {
            if !current.contains(v) {
                let ((env, time), role) = v;
                payload.push(json!({ "DeleteRequest": { "Key": key(&format!("{env}_release|{}", role.to_s()), &format!("{}|{id}", iso(*time))) } }));
            }
        }
        t.batch_write(payload).await?;
        self.was = (self.show_ats.clone(), self.target_roles.clone(), self.published.clone());
        Ok(())
    }

    /// `delete`.
    pub(crate) async fn delete(&mut self, t: &Table) -> Result<(), Fallback> {
        self.load_all_langs(t).await?;
        let id = self.id_s();
        let created_at = self.created_at.unwrap_or(t.now.naive_utc());
        let key = |p: &str, r: &str| json!({ "DeleteRequest": { "Key": { "PartitionKey": { "S": p }, "RangeKey": { "S": r } } } });
        let mut payload = vec![key(&id, "info"), key("all_notes", &format!("{}|{id}", iso(created_at)))];
        payload.extend(self.langs.iter().map(|(lang, _)| key(&id, &format!("lang|{}", lang.to_s()))));
        for ((env, time), role) in product(&self.show_ats, &self.target_roles)? {
            payload.push(key(&format!("{env}_release|{}", role.to_s()), &format!("{}|{id}", iso(time))));
        }
        t.batch_write(payload).await
    }

    /// `as_json` (`attributes`: id, show_ats, target_roles, published,
    /// langs), without langs for `except: ["langs"]`.
    pub(crate) fn to_json(&self, langs: bool) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), self.id.to_json());
        m.insert("show_ats".into(), Value::Object(self.show_ats.iter().map(|(k, t)| (k.clone(), json!(iso(*t)))).collect()));
        m.insert("target_roles".into(), self.target_roles.to_json());
        m.insert("published".into(), self.published.to_json());
        if langs {
            m.insert("langs".into(), Value::Object(self.langs.iter().map(|(k, v)| (k.to_s(), v.to_json())).collect()));
        }
        Value::Object(m)
    }
}

/// `show_ats.to_a.product(target_roles)`.
fn product(show_ats: &[(String, NaiveDateTime)], roles: &Rb) -> Result<Vec<((String, NaiveDateTime), Rb)>, Fallback> {
    let Rb::List(roles) = roles else {
        return Err(Fallback::raised("TypeError", format!("no implicit conversion of {} into Array", roles.class())));
    };
    Ok(show_ats.iter().flat_map(|sa| roles.iter().map(move |r| (sa.clone(), r.clone()))).collect())
}

/// A translation item as `{title:, description:, url:}`.
fn translation(item: &Map<String, Value>) -> Rb {
    let get = |k: &str| item.get(k).map_or(Rb::Nil, Rb::from_attr);
    Rb::Map(vec![("title".into(), get("Title")), ("description".into(), get("Description")), ("url".into(), get("Url"))])
}

/// `ReleaseNote.find(id, include_langs:)`; `None` for `RecordNotFound`.
pub(crate) async fn find(t: &Table, id: &str, include_langs: bool) -> Result<Option<Note>, Fallback> {
    let body = json!({ "RequestItems": { &t.name: { "Keys": [{ "PartitionKey": { "S": id }, "RangeKey": { "S": "info" } }] } } });
    let res = t.call("BatchGetItem", body).await?;
    let Some(items) = res["Responses"][&t.name].as_array() else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'length' for nil".into()));
    };
    if items.len() != 1 {
        return Ok(None);
    }
    let mut notes = load_raw_records(t, items, include_langs).await?;
    Ok(notes.pop())
}

/// `load_raw_records`.
async fn load_raw_records(t: &Table, items: &[Value], include_langs: bool) -> Result<Vec<Note>, Fallback> {
    let now = t.now.naive_utc();
    let mut notes = items.iter().filter_map(Value::as_object).map(|i| Note::from_item(i, now)).collect::<Result<Vec<_>, _>>()?;
    if include_langs {
        for n in &mut notes {
            n.load_all_langs(t).await?;
        }
    }
    Ok(notes)
}

/// One page of `ReleaseNote.paginated`: the notes and whether DynamoDB
/// returned a `LastEvaluatedKey`.
pub(crate) async fn page(t: &Table, after: Option<&str>, per_page: i64, include_langs: bool) -> Result<(Vec<Note>, bool), Fallback> {
    let start = after.map(|b| json!({ "PartitionKey": { "S": "all_notes" }, "RangeKey": { "S": b } }));
    let res = t.query("PartitionKey = :id", &[(":id", "all_notes")], Some(per_page), false, start).await?;
    let items = res["Items"].as_array().cloned().unwrap_or_default();
    let notes = load_raw_records(t, &items, include_langs).await?;
    Ok((notes, !res["LastEvaluatedKey"].is_null()))
}

/// `Bookmarker.bookmark_for(note)`.
pub(crate) fn bookmark_for(n: &Note) -> String {
    format!("{}|{}", n.created_at.map(iso).unwrap_or_default(), n.id_s())
}

/// `ReleaseNotesController#release_notes_for_user`'s notes, each with its
/// `note[lang] || note["en"]` loaded, newest first (at most 10).
pub(crate) async fn for_user(t: &Table, env: &str, roles: &[&str], lang: Option<&str>) -> Result<Vec<(Note, Rb)>, Fallback> {
    let mut all = Vec::new();
    let now = iso(t.now.naive_utc());
    for role in roles {
        // `ReleaseNote.latest(env:, role:, limit: 10)`
        let res = t
            .query("PartitionKey = :id AND RangeKey <= :sort", &[(":id", &format!("{env}_release|{role}")), (":sort", &now)], Some(10), false, None)
            .await?;
        let items = res["Items"].as_array().cloned().unwrap_or_default();
        for mut n in load_raw_records(t, &items, false).await? {
            let mut text = n.lang(t, lang).await?;
            if !text.truthy() {
                text = n.lang(t, Some("en")).await?;
            }
            all.push((n, text));
        }
    }
    let mut keyed = Vec::with_capacity(all.len());
    for (n, text) in all {
        let Some(at) = n.show_at(env) else {
            return Err(Fallback::raised("ArgumentError", "comparison of NilClass with Time failed".into()));
        };
        keyed.push((at, n, text));
    }
    keyed.sort_by_key(|(at, _, _)| *at);
    keyed.reverse();
    keyed.truncate(10);
    Ok(keyed.into_iter().map(|(_, n, text)| (n, text)).collect())
}
