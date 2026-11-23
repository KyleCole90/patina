//! Rails `params` as the API reads them: the query string, merged over a
//! form or JSON body, as one tree. Rack builds the tree from form keys
//! (`a=1&a=2` keeps the last, `a[]=1&a[]=2` is a list, `a[b]=1` a hash,
//! `a[][b]=1` a list of hashes); a JSON body keeps its types.

use indexmap::IndexMap;

use super::paginate::ruby_to_i;

/// `Rack::Utils.param_depth_limit`: deeper keys raise `ParamsTooDeepError`.
const DEPTH_LIMIT: usize = 32;
/// `RACK_QUERY_PARSER_PARAMS_LIMIT`'s default: more pairs raise `QueryLimitError`.
const PARAMS_LIMIT: usize = 4096;
/// `JSON.parse`'s `max_nesting`.
const JSON_DEPTH_LIMIT: usize = 100;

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

    /// `hash[key]`, for a hash.
    pub fn get(&self, key: &str) -> Option<&Param> {
        match self {
            Param::Hash(h) => h.get(key),
            _ => None,
        }
    }

    /// A JSON value as Rails' `params` holds it: `nil`s dropped from arrays.
    fn from_json(v: serde_json::Value) -> Param {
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
}

impl Params {
    pub fn from_query(raw: &str) -> Params {
        let query: Vec<(String, String)> = form_urlencoded::parse(raw.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut tree = Hash::new();
        let malformed = !rack_parse(&mut tree, raw_count(raw.as_bytes()), query.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        Params { query, tree, malformed }
    }

    /// Adds an `application/x-www-form-urlencoded` body.
    pub fn with_form(self, body: &[u8]) -> Params {
        let mut tree = Hash::new();
        let pairs: Vec<_> = form_urlencoded::parse(body).collect();
        let ok = rack_parse(&mut tree, raw_count(body), pairs.iter().map(|(k, v)| (k.as_ref(), v.as_ref())));
        self.under(tree, ok)
    }

    /// Adds a JSON object body.
    pub fn with_json(self, body: serde_json::Map<String, serde_json::Value>) -> Params {
        let ok = 1 + body.values().map(nesting).max().unwrap_or(0) <= JSON_DEPTH_LIMIT;
        let tree = body.into_iter().map(|(k, v)| (k, Param::from_json(v))).collect();
        self.under(tree, ok)
    }

    /// `request_parameters.merge(query_parameters)`: a query key replaces
    /// the body's whole value.
    fn under(mut self, mut body: Hash, ok: bool) -> Params {
        body.extend(std::mem::take(&mut self.tree));
        self.tree = body;
        self.malformed |= !ok;
        self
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

/// The pairs Rack counts: `split(/& */)` pieces, trailing empties dropped.
fn raw_count(raw: &[u8]) -> usize {
    let n = raw.split(|&b| b == b'&').count();
    let trailing = raw.iter().rev().take_while(|&&b| b == b'&').count();
    n.saturating_sub(trailing)
}

/// Rack's `parse_nested_query`: false when Rack would raise.
fn rack_parse<'a>(tree: &mut Hash, raw: usize, pairs: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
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
fn rack_insert(tree: &mut Hash, key: &str, value: &str) -> bool {
    match segments(key) {
        Some(segs) if segs[0].is_empty() => true,
        // each named level is one `_normalize_params` call
        Some(segs) if segs.iter().filter(|s| !s.is_empty()).count() > DEPTH_LIMIT => false,
        Some(segs) => insert(tree, &segs, value),
        None => false,
    }
}

fn insert(hash: &mut Hash, segs: &[&str], value: &str) -> bool {
    let (k, rest) = (segs[0], &segs[1..]);
    let slot = hash.entry(k.to_string()).or_insert_with(|| match rest.first() {
        None => Param::Null,
        Some(&"") => Param::List(vec![]),
        Some(_) => Param::Hash(Hash::new()),
    });
    match (rest.first(), slot) {
        (None, slot) => {
            *slot = Param::Str(value.to_string());
            true
        }
        (Some(&""), Param::List(items)) if rest.len() == 1 => {
            items.push(Param::Str(value.to_string()));
            true
        }
        (Some(&""), Param::List(items)) => {
            let child = &rest[1..];
            match items.last_mut() {
                Some(Param::Hash(last)) if !has_path(last, child) => insert(last, child, value),
                _ => {
                    let mut h = Hash::new();
                    let ok = insert(&mut h, child, value);
                    items.push(Param::Hash(h));
                    ok
                }
            }
        }
        (Some(_), Param::Hash(sub)) => insert(sub, rest, value),
        _ => false,
    }
}

/// `params_hash_has_key?`: a path with a list in it never matches.
fn has_path(hash: &Hash, segs: &[&str]) -> bool {
    if segs.iter().any(|s| s.is_empty()) {
        return false;
    }
    let Some(mut at) = hash.get(segs[0]) else { return false };
    for s in &segs[1..] {
        match at.get(s) {
            Some(v) => at = v,
            None => return false,
        }
    }
    true
}

/// How many arrays and objects `v` nests, itself included.
fn nesting(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::Array(a) => 1 + a.iter().map(nesting).max().unwrap_or(0),
        serde_json::Value::Object(o) => 1 + o.values().map(nesting).max().unwrap_or(0),
        _ => 0,
    }
}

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
    use super::*;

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
        // depth: 32 named levels parse, 33 raise ParamsTooDeepError
        assert!(!Params::from_query(&deep(32)).malformed());
        assert!(Params::from_query(&deep(33)).malformed());
        assert!(Params::from_query("").with_form(deep(10_000).as_bytes()).malformed());
        // `[]` levels don't count toward the depth
        assert!(!Params::from_query(&format!("{}[][c]=1", &deep(31)[..deep(31).len() - 2])).malformed());
        // count: 4096 pairs parse, 4097 raise QueryLimitError
        let wide = |n: usize| (0..n).map(|i| format!("k{i}=v")).collect::<Vec<_>>().join("&");
        let p = Params::from_query(&wide(4096));
        assert!(!p.malformed() && p.get("k4095") == Some("v"));
        assert!(Params::from_query(&wide(4097)).malformed());
        assert!(Params::from_query("").with_form(wide(200_000).as_bytes()).malformed());
        // JSON: 100 levels parse, 101 is past JSON.parse's max_nesting
        let nested = |n: usize| {
            let v: serde_json::Value = serde_json::from_str(&format!("{}1{}", "[".repeat(n - 1), "]".repeat(n - 1))).unwrap();
            let mut m = serde_json::Map::new();
            m.insert("a".into(), v);
            Params::from_query("").with_json(m)
        };
        assert!(!nested(100).malformed());
        assert!(nested(101).malformed());
    }
}
