//! Rails `params` as the API reads them: the query string, merged over a
//! form or JSON body, as one tree. Rack builds the tree from form keys
//! (`a=1&a=2` keeps the last, `a[]=1&a[]=2` is a list, `a[b]=1` a hash,
//! `a[][b]=1` a list of hashes); a JSON body keeps its types.

use indexmap::IndexMap;

use super::paginate::ruby_to_i;

/// `ActionDispatch::ParamBuilder`'s depth limit: deeper keys raise `ParamsTooDeepError`.
const DEPTH_LIMIT: usize = 100;
/// `RACK_QUERY_PARSER_PARAMS_LIMIT`'s default: more pairs raise `QueryLimitError`.
const PARAMS_LIMIT: usize = 4096;

type Hash = IndexMap<String, Param>;

/// One value in `params`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Param {
    Str(String),
    /// A JSON number, as its JSON text.
    Num(String),
    Bool(bool),
    Null,
    List(Vec<Param>),
    Hash(Hash),
}

pub fn is_float(number: &str) -> bool {
    number.contains(['.', 'e', 'E']) || matches!(number, "NaN" | "Infinity" | "-Infinity")
}

impl Param {
    /// `value.to_s` for a scalar; `None` for nil, a list or a hash.
    pub fn text(&self) -> Option<&str> {
        match self {
            Param::Str(s) | Param::Num(s) => Some(s),
            Param::Bool(true) => Some("true"),
            Param::Bool(false) => Some("false"),
            _ => None,
        }
    }

    pub fn ruby_class(&self) -> &'static str {
        match self {
            Param::Null => "NilClass",
            Param::Str(_) => "String",
            Param::Bool(true) => "TrueClass",
            Param::Bool(false) => "FalseClass",
            Param::Num(s) if is_float(s) => "Float",
            Param::Num(_) => "Integer",
            Param::List(_) => "Array",
            Param::Hash(_) => "Hash",
        }
    }

    /// Ruby's `value.to_s` for any param: a list or hash prints its
    /// `inspect` (`Parameters#to_s` is its hash's), nil prints `""`.
    pub fn ruby_to_s(&self) -> String {
        match self {
            Param::Str(s) => s.clone(),
            Param::Num(n) => ruby_num_to_s(n),
            Param::Bool(b) => b.to_string(),
            Param::Null => String::new(),
            Param::List(_) | Param::Hash(_) => self.ruby_inspect(),
        }
    }

    /// Ruby 3.4's `value.inspect` (`{"a" => 1}`).
    pub fn ruby_inspect(&self) -> String {
        match self {
            Param::Null => "nil".into(),
            Param::Str(s) => ruby_str_inspect(s),
            Param::Num(n) => ruby_num_to_s(n),
            Param::Bool(b) => b.to_string(),
            Param::List(items) => format!("[{}]", items.iter().map(Param::ruby_inspect).collect::<Vec<_>>().join(", ")),
            Param::Hash(h) => format!(
                "{{{}}}",
                h.iter()
                    .map(|(k, v)| format!("{} => {}", ruby_str_inspect(k), v.ruby_inspect()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// `ActiveModel::Type::Boolean#cast`: nil and `""` are nil, the
    /// `FALSE_VALUES` (`false`, `0`, `"0"`, `"f"`, `"F"`, `"false"`,
    /// `"FALSE"`, `"off"`, `"OFF"`) false, anything else, a list or hash
    /// included, true. A JSON `0.0` is true (`FALSE_VALUES` is a Set).
    pub fn ar_bool(&self) -> Option<bool> {
        match self {
            Param::Null => None,
            Param::Bool(b) => Some(*b),
            Param::Str(s) | Param::Num(s) => match s.as_str() {
                "" => None,
                "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(false),
                _ => Some(true),
            },
            Param::List(_) | Param::Hash(_) => Some(true),
        }
    }

    /// `value.blank?`: nil, a whitespace-only string, an empty list or hash
    /// (`false.blank?` is true, but `require` lets `false` through).
    pub fn blank(&self) -> bool {
        match self {
            Param::Null => true,
            Param::Str(s) => s.chars().all(char::is_whitespace),
            Param::List(l) => l.is_empty(),
            Param::Hash(h) => h.is_empty(),
            Param::Num(_) | Param::Bool(_) => false,
        }
    }

    /// `hash[key]`, for a hash.
    pub fn get(&self, key: &str) -> Option<&Param> {
        match self {
            Param::Hash(h) => h.get(key),
            _ => None,
        }
    }

    /// The param as JSON (a form string stays a string), to re-run as another
    /// endpoint's JSON body.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value;
        match self {
            Param::Str(s) => Value::String(s.clone()),
            Param::Num(n) if matches!(n.as_str(), "Infinity" | "-Infinity" | "NaN") => Value::Null,
            Param::Num(n) => serde_json::from_str(n).unwrap_or_else(|_| Value::String(n.clone())),
            Param::Bool(b) => Value::Bool(*b),
            Param::Null => Value::Null,
            Param::List(l) => Value::Array(l.iter().map(Param::to_json).collect()),
            Param::Hash(h) => Value::Object(h.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }

    pub fn from_json(v: serde_json::Value) -> Param {
        use serde_json::Value;
        match v {
            Value::Null => Param::Null,
            Value::Bool(b) => Param::Bool(b),
            Value::Number(n) => Param::Num(n.to_string()),
            Value::String(s) => Param::Str(s),
            Value::Array(a) => Param::List(a.into_iter().filter(|v| !v.is_null()).map(Param::from_json).collect()),
            Value::Object(o) => Param::Hash(o.into_iter().map(|(k, v)| (k, Param::from_json(v))).collect()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Params {
    /// `request.query_parameters` as raw pairs, for [`Params::to_query`].
    query: Vec<(String, String)>,
    /// `params`: the body's tree with the query's keys over it.
    tree: Hash,
    /// A key Rack refuses (`a=1&a[b]=2`); Rails answers 400.
    malformed: bool,
    /// `Rack::MethodOverride` turned this POST into another verb.
    pub rack_override: bool,
}

impl Params {
    /// AuthenticationMethods#filter_includes changes controller params
    /// only. Pagination still uses the original query string.
    pub(crate) fn filter_includes(&mut self, login: Option<&crate::auth::Login>) {
        let Some(crate::Source::Token(token)) = login.map(|l| &l.source) else { return };
        if !token.filter_includes {
            return;
        }
        for key in ["include", "includes"] {
            if let Some(Param::List(items)) = self.tree.get_mut(key) {
                items.retain(|v| matches!(v, Param::Str(s) if s == "uuid"));
                items.truncate(1);
            } else {
                self.tree.shift_remove(key);
            }
        }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&String, &Param)> {
        self.tree.iter()
    }

    pub fn from_query(raw: &str) -> Params {
        let query: Vec<(String, String)> = form_urlencoded::parse(raw.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut tree = Hash::new();
        let valued = has_value(raw.as_bytes());
        let malformed = !rack_parse(&mut tree, raw_count(raw.as_bytes()), with_nils(query.iter().map(|(k, v)| (k.as_str(), v.as_str())), &valued));
        Params { query, tree, malformed, rack_override: false }
    }

    /// Whether `Rack::MethodOverride` changed this POST's verb: a `_method`
    /// that the router must see again, unlike one Rack ignores.
    pub fn rack_override(&self) -> bool {
        self.rack_override
    }

    /// Adds an `application/x-www-form-urlencoded` body.
    /// Rack 3.2's `Rack::QueryParser::BYTESIZE_LIMIT` rejects bodies > 4 MiB.
    pub fn with_form(self, body: &[u8]) -> Params {
        if body.len() > FORM_BYTESIZE_LIMIT {
            return self.under(Hash::new(), false);
        }
        let mut tree = Hash::new();
        let pairs: Vec<_> = form_urlencoded::parse(body).collect();
        let valued = has_value(body);
        let ok = rack_parse(&mut tree, raw_count(body), with_nils(pairs.iter().map(|(k, v)| (k.as_ref(), v.as_ref())), &valued));
        self.under(tree, ok)
    }

    /// Adds text fields, leaving file contents to upload handlers.
    /// Invalid framing or invalid UTF-8 in a text field raises before dispatch.
    pub fn with_multipart(self, content_type: &str, body: &[u8]) -> Option<Params> {
        Some(self.with_fields(&multipart_fields(content_type, body)?))
    }

    /// Add decoded form fields, preserving Rack's nested-key handling.
    pub fn with_fields(self, pairs: &[(String, String)]) -> Params {
        let mut tree = Hash::new();
        let ok = rack_parse(&mut tree, 0, pairs.iter().map(|(k, v)| (k.as_str(), Some(v.as_str()))));
        self.under(tree, ok)
    }

    /// ActionDispatch wraps non-object JSON and compacts nils in arrays.
    pub fn with_parsed_json(self, mut value: Param) -> Params {
        fn compact(v: &mut Param) {
            match v {
                Param::List(items) => {
                    items.retain(|v| !matches!(v, Param::Null));
                    items.iter_mut().for_each(compact);
                }
                Param::Hash(map) => map.values_mut().for_each(compact),
                _ => {}
            }
        }
        compact(&mut value);
        let tree = match value {
            Param::Hash(map) => map,
            v => Hash::from_iter([("_json".to_string(), v)]),
        };
        self.under(tree, true)
    }

    /// Adds a JSON object body.
    pub fn with_json(self, body: serde_json::Map<String, serde_json::Value>) -> Params {
        let tree = body.into_iter().map(|(k, v)| (k, Param::from_json(v))).collect();
        self.under(tree, true)
    }

    /// `request_parameters.merge(query_parameters)`: a query key replaces
    /// the body's whole value.
    fn under(mut self, mut body: Hash, ok: bool) -> Params {
        body.extend(std::mem::take(&mut self.tree));
        self.tree = body;
        self.malformed |= !ok;
        self
    }

    /// `params` (the body's and the query's, before the path's) as JSON, in
    /// Rails' key order: what `params.to_json` gives once the action adds
    /// the path parameters after them.
    pub fn tree_json(&self) -> serde_json::Map<String, serde_json::Value> {
        self.tree.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()
    }

    /// Drops a top-level key (a `_method` a handler already routed on).
    pub fn remove(&mut self, name: &str) {
        self.tree.shift_remove(name);
        self.query.retain(|(k, _)| k != name);
    }

    /// Rack refused a key, so Rails would answer 400.
    pub fn malformed(&self) -> bool {
        self.malformed
    }

    /// `params[a][b]` for `name` = `a[b]`, typed.
    pub fn value(&self, name: &str) -> Option<&Param> {
        let segs = segments(name)?;
        if segs.iter().any(|s| s.is_empty()) {
            return None;
        }
        let mut at = self.tree.get(segs[0])?;
        for s in &segs[1..] {
            at = at.get(s)?;
        }
        Some(at)
    }

    /// `params.require(name)`: the value unless it's missing or blank
    /// (`present? || value == false`), else `ActionController::ParameterMissing`,
    /// which Rails rescues at `:info` (no `ErrorReport`) into a 400.
    pub fn require(&self, name: &str) -> Result<&Param, super::ApiError> {
        match self.value(name) {
            Some(v) if !v.blank() || *v == Param::Bool(false) => Ok(v),
            _ => Err(super::ApiError::param_missing(name)),
        }
    }

    /// `params[name].to_s` for a scalar (the last one a form gave).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.value(name)?.text()
    }

    /// `params.key?(name)`, at any depth.
    pub fn has(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// `params[name]` for a `name[]=` list.
    pub fn list(&self, name: &str) -> Vec<&str> {
        match self.value(name) {
            Some(Param::List(items)) => items.iter().filter_map(Param::text).collect(),
            _ => vec![],
        }
    }

    /// `Api.value_to_array(params[name])`: a `name[]` list, or a comma string.
    /// `include[]` and friends; each endpoint ignores values it doesn't know.
    pub fn array(&self, name: &str) -> Vec<String> {
        match self.get(name) {
            Some(s) => s.split(',').filter(|p| !p.is_empty()).map(str::to_string).collect(),
            None => self.list(name).into_iter().map(str::to_string).collect(),
        }
    }

    /// `value_to_boolean(params[name])`, with a missing param as false.
    pub fn boolean(&self, name: &str) -> bool {
        match self.get(name).map(str::to_ascii_lowercase).as_deref() {
            None => false,
            Some("yes" | "y" | "true" | "t" | "on" | "1") => true,
            Some("no" | "n" | "false" | "f" | "off" | "0") => false,
            Some(other) => ruby_to_i(other) != 0,
        }
    }

    /// `request.query_parameters.except(*exclude).to_query`: keys sorted,
    /// lists as `k%5B%5D=v`, values `CGI.escape`d.
    pub fn to_query(&self, exclude: &[&str]) -> String {
        let query = &self.query;
        let top = |k: &str| k.split('[').next().unwrap_or(k).to_string();
        let mut keys: Vec<String> = query.iter().map(|(k, _)| top(k)).collect();
        keys.sort();
        keys.dedup();
        let mut out = Vec::new();
        for key in keys.iter().filter(|k| !exclude.contains(&k.as_str())) {
            let pairs: Vec<&(String, String)> = query.iter().filter(|(k, _)| top(k) == *key).collect();
            let lists: Vec<&&(String, String)> = pairs.iter().filter(|(k, _)| k.ends_with("[]")).collect();
            if !lists.is_empty() {
                out.extend(lists.iter().map(|(k, v)| format!("{}={}", cgi_escape(k), cgi_escape(v))));
            } else {
                // a scalar or `k[sub]` keys: the last value of each, sorted
                let mut named: Vec<(&str, &str)> = Vec::new();
                for (k, v) in &pairs {
                    match named.iter_mut().find(|(n, _)| n == k) {
                        Some(slot) => slot.1 = v,
                        None => named.push((k, v)),
                    }
                }
                named.sort();
                out.extend(named.iter().map(|(k, v)| format!("{}={}", cgi_escape(k), cgi_escape(v))));
            }
        }
        out.join("&")
    }
}

/// `a[b][]` as `["a", "b", ""]`. `None` for a key Rack can't split.
fn segments(name: &str) -> Option<Vec<&str>> {
    let (first, mut rest) = match name.find('[') {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    let mut out = vec![first];
    while !rest.is_empty() {
        let inner = rest.strip_prefix('[')?;
        let close = inner.find(']')?;
        out.push(&inner[..close]);
        rest = &inner[close + 1..];
    }
    Some(out)
}

/// `Rack::QueryParser::BYTESIZE_LIMIT` (4 MiB).
pub const FORM_BYTESIZE_LIMIT: usize = 4 * 1024 * 1024;
/// `Rack::Multipart::Parser::BUFFERED_UPLOAD_BYTESIZE_LIMIT` (16 MiB) across
/// non-file parts; file parts stream to disk with no retained-size cap.
pub const MULTIPART_RETAINED_LIMIT: usize = 16 * 1024 * 1024;
/// `Rack::Multipart.multipart_part_limit`.
const MULTIPART_PART_LIMIT: usize = 128;

/// The text fields of a multipart body. Upload handlers read file bytes
/// separately via `split_upload`; binary parts must never be decoded as text.
pub fn multipart_fields(content_type: &str, body: &[u8]) -> Option<Vec<(String, String)>> {
    let Some(boundary) = crate::file_store::extract_boundary(content_type) else {
        return Some(Vec::new());
    };
    if boundary.is_empty() || boundary.len() > 70 {
        return None;
    }
    let delim = format!("--{boundary}");
    let marker = format!("\r\n{delim}");
    let first = body.windows(delim.len()).position(|w| w == delim.as_bytes())?;
    if first > 16 * 1024 {
        return None;
    }
    let mut rest = &body[first + delim.len()..];
    let mut out = Vec::new();
    let mut files = 0;
    let mut parts = 0;
    let mut retained_size = 0usize;
    while !rest.starts_with(b"--") {
        parts += 1;
        if parts >= 4096 {
            return None;
        }
        rest = rest.strip_prefix(b"\r\n")?;
        let end = rest.windows(marker.len() + 2).position(|w| {
            w.starts_with(marker.as_bytes()) && matches!(&w[marker.len()..], b"\r\n" | b"--")
        })?;
        let part = &rest[..end];
        rest = &rest[end + marker.len()..];
        let header_end = part.windows(4).position(|w| w == b"\r\n\r\n")?;
        if header_end > 64 * 1024 {
            return None;
        }
        let head = std::str::from_utf8(&part[..header_end]).ok()?;
        let header = |key: &str| head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case(key).then(|| value.trim())
        });
        let mut name = None;
        let mut filename = None;
        if let Some(disposition) = header("content-disposition").filter(|s| s.len() <= 1536) {
            let mut params = disposition.split_once(';')?.1;
            for _ in 0..16 {
                let Some((key, raw)) = params.split_once('=') else { break };
                let mut value = String::new();
                if let Some(quoted) = raw.strip_prefix('"') {
                    let mut chars = quoted.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => value.push(chars.next()?),
                            _ => value.push(c),
                        }
                    }
                    params = chars.as_str().strip_prefix(';').unwrap_or("");
                } else {
                    let (v, tail) = raw.split_once(';').unwrap_or((raw, ""));
                    value.push_str(v.trim_end());
                    params = tail;
                }
                match key.trim_start() {
                    "name" => name = Some(value),
                    "filename" | "filename*" => filename = Some(value),
                    _ => {}
                }
            }
        } else {
            name = header("content-id").map(str::to_owned);
        }
        if filename.is_some() {
            files += 1;
            if files >= MULTIPART_PART_LIMIT {
                return None;
            }
            continue;
        }
        let value_bytes = &part[header_end + 4..];
        retained_size = retained_size.saturating_add(value_bytes.len());
        if retained_size > MULTIPART_RETAINED_LIMIT {
            return None;
        }
        let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| {
            format!("{}[]", header("content-type").unwrap_or("text/plain"))
        });
        out.push((name, std::str::from_utf8(value_bytes).ok()?.to_owned()));
    }
    Some(out)
}

/// The pairs Rack counts: `split(/& */)` pieces, trailing empties dropped.
fn raw_count(raw: &[u8]) -> usize {
    let n = raw.split(|&b| b == b'&').count();
    let trailing = raw.iter().rev().take_while(|&&b| b == b'&').count();
    n.saturating_sub(trailing)
}

/// For each pair `form_urlencoded::parse` yields (it skips empty pieces),
/// whether it had an `=`. Rack reads `a` (no `=`) as `a => nil`, not `""`.
fn has_value(raw: &[u8]) -> Vec<bool> {
    raw.split(|&b| b == b'&').filter(|p| !p.is_empty()).map(|p| p.contains(&b'=')).collect()
}

fn with_nils<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>, valued: &[bool]) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
    let valued = valued.to_vec();
    pairs.enumerate().map(move |(i, (k, v))| (k, (valued.get(i) != Some(&false)).then_some(v)))
}

/// Rack's `parse_nested_query`: false when Rack would raise. A `None` value is
/// Rack's `nil` (a pair without `=`).
fn rack_parse<'a>(tree: &mut Hash, raw: usize, pairs: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> bool {
    if raw > PARAMS_LIMIT {
        return false;
    }
    let mut count = 0;
    for (k, v) in pairs {
        count += 1;
        if count > PARAMS_LIMIT || !rack_insert(tree, k, v) {
            return false;
        }
    }
    true
}

/// Rack's `normalize_params` for one form pair. False when Rack would raise.
fn rack_insert(tree: &mut Hash, key: &str, value: Option<&str>) -> bool {
    normalize(tree, key, value, 0).is_ok()
}

/// What `_normalize_params` returns: the hash it was given, `[v]`, or nil.
enum Ret {
    Same,
    Wrapped(Option<String>),
    Nil,
}

impl Ret {
    /// The value Rack stores for the return, given the hash it was handed.
    /// `nil`s are left out, as Rails' deep munge drops them from arrays.
    fn into_param(self, h: Hash) -> Param {
        match self {
            Ret::Same => Param::Hash(h),
            // deep munge turns `[nil]` into `[]`
            Ret::Wrapped(v) => Param::List(v.map(Param::Str).into_iter().collect()),
            Ret::Nil => Param::Null,
        }
    }
}

/// A port of Rack 3's `QueryParser#_normalize_params`. `Err` is a raise:
/// `ParamsTooDeepError` or `ParameterTypeError`.
fn normalize(params: &mut Hash, name: &str, v: Option<&str>, depth: usize) -> Result<Ret, ()> {
    let scalar = || v.map_or(Param::Null, |v| Param::Str(v.to_string()));
    if depth >= DEPTH_LIMIT {
        return Err(());
    }
    let (k, after) = if depth == 0 {
        match name.get(1..).and_then(|r| r.find('[')) {
            Some(i) => (&name[..i + 1], &name[i + 1..]),
            None => (name, ""),
        }
    } else if let Some(rest) = name.strip_prefix("[]") {
        ("[]", rest)
    } else if let Some(close) = name.strip_prefix('[').and_then(|r| r.find(']')) {
        (&name[1..close + 1], &name[close + 2..])
    } else {
        (name, "")
    };
    if k.is_empty() {
        return Ok(Ret::Nil);
    }
    if after.is_empty() {
        if k == "[]" && depth != 0 {
            return Ok(Ret::Wrapped(v.map(str::to_string)));
        }
        params.insert(k.to_string(), scalar());
    } else if after == "[" {
        params.insert(name.to_string(), scalar());
    } else if after == "[]" {
        match params.entry(k.to_string()).or_insert_with(|| Param::List(vec![])) {
            // deep munge drops the `nil`s Rack pushes
            Param::List(items) => items.extend(v.map(|v| Param::Str(v.to_string()))),
            _ => return Err(()),
        }
    } else if let Some(tail) = after.strip_prefix("[]") {
        // `x[][y]` is a hash inside the array; anything else nests further
        let child = tail
            .strip_prefix('[')
            .and_then(|t| t.strip_suffix(']'))
            .filter(|c| !c.is_empty() && !c.contains(['[', ']']))
            .unwrap_or(tail);
        let Param::List(items) = params.entry(k.to_string()).or_insert_with(|| Param::List(vec![])) else {
            return Err(());
        };
        match items.last_mut() {
            Some(Param::Hash(last)) if !hash_has_key(last, child) => {
                normalize(last, child, v, depth + 1)?;
            }
            _ => {
                let mut h = Hash::new();
                match normalize(&mut h, child, v, depth + 1)?.into_param(h) {
                    Param::Null => {}
                    p => items.push(p),
                }
            }
        }
    } else {
        let slot = params.entry(k.to_string()).or_insert_with(|| Param::Hash(Hash::new()));
        let Param::Hash(sub) = slot else { return Err(()) };
        let ret = normalize(sub, after, v, depth + 1)?;
        if !matches!(ret, Ret::Same) {
            *slot = ret.into_param(Hash::new());
        }
    }
    Ok(Ret::Same)
}

/// Rack's `params_hash_has_key?`.
fn hash_has_key(hash: &Hash, key: &str) -> bool {
    if key.contains("[]") {
        return false;
    }
    let mut at: Option<&Param> = None;
    for part in key.split(['[', ']']).filter(|p| !p.is_empty()) {
        let next = match at {
            None => hash.get(part),
            Some(Param::Hash(h)) => h.get(part),
            Some(_) => None,
        };
        match next {
            Some(p) => at = Some(p),
            None => return false,
        }
    }
    true
}

/// How many arrays and objects `v` nests, itself included.
/// `CGI.escape`.
pub fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn multipart_text_fields() {
        let ct = "multipart/form-data; boundary=----X";
        let body = "------X\r\nContent-Disposition: form-data; name=\"_method\"\r\n\r\nPUT\r\n------X\r\nContent-Disposition: form-data; name=\"item[title]\"\r\n\r\na\r\nb\r\n------X--\r\n";
        let p = Params::from_query("").with_multipart(ct, body.as_bytes()).unwrap();
        assert_eq!(p.get("_method"), Some("PUT"));
        assert_eq!(p.tree.get("item"), Some(&Param::Hash([("title".to_string(), Param::Str("a\r\nb".into()))].into_iter().collect())));
        let file = "------X\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhi\r\n------X--\r\n";
        let mut mixed = file.replace("------X--", "------X\r\nContent-Disposition: form-data; name=title\r\nContent-Type: text/plain\r\n\r\nok\r\n------X--").into_bytes();
        let pos = mixed.windows(4).position(|w| w == b"hi\r\n").unwrap();
        mixed[pos] = 0xff;
        let params = Params::from_query("").with_multipart(ct, &mixed).unwrap();
        assert_eq!(params.get("title"), Some("ok"));
        assert_eq!(params.get("f"), None);
        assert!(Params::from_query("").with_multipart(ct, &mixed[..pos]).is_none());
    }

    use super::*;

    #[test]
    fn a_key_without_equals_is_nil() {
        let p = Params::from_query("").with_form(b"assignment_set_id=100&student_id&l[]&h[k]&e=");
        assert_eq!(p.value("student_id"), Some(&Param::Null));
        assert_eq!(p.get("student_id"), None);
        assert!(p.has("student_id"));
        assert_eq!(p.get("assignment_set_id"), Some("100"));
        assert_eq!(p.value("l"), Some(&Param::List(vec![])));
        assert_eq!(p.value("h[k]"), Some(&Param::Null));
        assert_eq!(p.get("e"), Some(""));
        assert_eq!(Params::from_query("x&&y=1").value("x"), Some(&Param::Null));
    }

    #[test]
    fn reads_rails_style_params() {
        let p = Params::from_query("a=1&a=2&include[]=x&include[]=y&b=c,d&flag=on");
        assert_eq!(p.get("a"), Some("2"));
        assert_eq!(p.array("include"), ["x", "y"]);
        assert_eq!(p.array("b"), ["c", "d"]);
        assert!(p.boolean("flag") && !p.boolean("missing"));
        assert_eq!(
            p.to_query(&["a"]),
            "b=c%2Cd&flag=on&include%5B%5D=x&include%5B%5D=y"
        );
        assert_eq!(cgi_escape("a b/é~"), "a+b%2F%C3%A9~");
    }

    #[test]
    fn nests_like_rack() {
        let p = Params::from_query("").with_form(b"g[title]=T&g[s][r0][name]=A&g[s][r0][value]=94&e[][n]=a&e[][v]=1&e[][n]=b");
        assert_eq!(p.get("g[title]"), Some("T"));
        assert_eq!(p.get("g[s][r0][value]"), Some("94"));
        let Some(Param::List(e)) = p.value("e") else { panic!("list") };
        assert_eq!(e.len(), 2);
        assert_eq!(e[1].get("n").and_then(Param::text), Some("b"));
        assert!(Params::from_query("a=1&a[b]=2").malformed());
        // `a[][]` nests arrays; a bracket that never closes is a plain key
        assert_eq!(
            Params::from_query("a[][]=1").value("a"),
            Some(&Param::List(vec![Param::List(vec![Param::Str("1".into())])]))
        );
        assert_eq!(Params::from_query("a[b=1").value("a").and_then(|a| a.get("[b")), Some(&Param::Str("1".into())));
        assert!(Params::from_query("[a]=1").tree.contains_key("[a]"));
        let p = Params::from_query("a[][x]=1&a[][y]=2&a[][x]=3&b[c][]=4&b[c][]=5&a[][z][w]=7");
        let Some(Param::List(a)) = p.value("a") else { panic!("list") };
        assert_eq!(a.len(), 2);
        assert_eq!(a[1].get("z").and_then(|z| z.get("w")).and_then(Param::text), Some("7"));
        assert_eq!(p.list("b[c]"), ["4", "5"]);
    }

    #[test]
    fn query_wins_over_body() {
        let p = Params::from_query("a=q&c[x]=1").with_form(b"a=b&b=2&c[y]=2");
        assert_eq!((p.get("a"), p.get("b")), (Some("q"), Some("2")));
        assert!(!p.has("c[y]"));
        let body = serde_json::json!({"a": "j", "n": 1.5, "t": true, "l": [null, "x"], "z": null});
        let p = Params::from_query("").with_json(body.as_object().unwrap().clone());
        assert_eq!((p.get("n"), p.get("t"), p.list("l")), (Some("1.5"), Some("true"), vec!["x"]));
        assert!(p.has("z") && p.get("z").is_none());
    }

    fn deep(levels: usize) -> String {
        format!("a{}=1", "[b]".repeat(levels - 1))
    }

    #[test]
    fn enforces_racks_limits() {
        // depth (Rails 8's ParamBuilder, measured): 100 named levels parse,
        // 101 raise ParamsTooDeepError
        assert!(!Params::from_query(&deep(100)).malformed());
        assert!(Params::from_query(&deep(101)).malformed());
        assert!(Params::from_query("").with_form(deep(10_000).as_bytes()).malformed());
        // `[]` takes two levels per call: 199 parse and 200 raise
        let lists = |n: usize| format!("a{}=1", "[]".repeat(n));
        assert!(!Params::from_query(&lists(199)).malformed());
        assert!(Params::from_query(&lists(200)).malformed());
        assert!(Params::from_query("").with_form(lists(5_000).as_bytes()).malformed());
        let mixed = |n: usize| format!("a{}=1", "[][b]".repeat(n));
        assert!(!Params::from_query(&mixed(99)).malformed());
        assert!(Params::from_query(&mixed(100)).malformed());
        // count: 4096 pairs parse, 4097 raise QueryLimitError
        let wide = |n: usize| (0..n).map(|i| format!("k{i}=v")).collect::<Vec<_>>().join("&");
        let p = Params::from_query(&wide(4096));
        assert!(!p.malformed() && p.get("k4095") == Some("v"));
        assert!(Params::from_query(&wide(4097)).malformed());
        assert!(Params::from_query("").with_form(wide(200_000).as_bytes()).malformed());
    }
}

/// `Integer#to_s` / `Float#to_s` of a JSON number's text: fixed notation
/// from 1e-4 up to 1e16 (exclusive), else `1.0e+16`.
pub fn ruby_num_to_s(n: &str) -> String {
    if !n.contains(['.', 'e', 'E']) {
        return n.to_string();
    }
    let Ok(v) = n.parse::<f64>() else { return n.to_string() };
    if v.is_infinite() {
        return if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // shortest round-trip digits, laid out as Ruby's `flo_to_s` does
    let sci = format!("{:e}", v.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let sign = if v < 0.0 { "-" } else { "" };
    if (-4..15).contains(&exp) {
        let point = exp + 1;
        let body = if point <= 0 {
            format!("0.{}{}", "0".repeat(point.unsigned_abs() as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
        };
        format!("{sign}{body}")
    } else {
        let frac = if digits.len() > 1 { &digits[1..] } else { "0" };
        let esign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{}.{frac}e{esign}{:02}", &digits[..1], exp.abs())
    }
}

/// `String#inspect` for a UTF-8 string.
pub fn ruby_str_inspect(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0c' => out.push_str("\\f"),
            '\x0b' => out.push_str("\\v"),
            '\x08' => out.push_str("\\b"),
            '\x07' => out.push_str("\\a"),
            '\x1b' => out.push_str("\\e"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
