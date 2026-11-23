//! Rails `params` as the API reads them: the query string, merged over a
//! form or JSON body, as one tree. Rack builds the tree from form keys
//! (`a=1&a=2` keeps the last, `a[]=1&a[]=2` is a list, `a[b]=1` a hash,
//! `a[][b]=1` a list of hashes); a JSON body keeps its types.

use super::paginate::ruby_to_i;

/// One value in `params`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Param {
    Str(String),
    /// A JSON number, as its JSON text.
    Num(String),
    Bool(bool),
    Null,
    List(Vec<Param>),
    Hash(Vec<(String, Param)>),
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
            Param::Hash(h) => h.iter().find(|(k, _)| k == key).map(|(_, v)| v),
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
    tree: Vec<(String, Param)>,
    /// A key Rack refuses (`a=1&a[b]=2`); Rails answers 400.
    malformed: bool,
}

impl Params {
    pub fn from_query(query: &str) -> Params {
        let query: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut tree = Vec::new();
        let malformed = !query.iter().all(|(k, v)| rack_insert(&mut tree, k, v));
        Params { query, tree, malformed }
    }

    /// Adds an `application/x-www-form-urlencoded` body.
    pub fn with_form(self, body: &[u8]) -> Params {
        let mut tree = Vec::new();
        let ok = form_urlencoded::parse(body).all(|(k, v)| rack_insert(&mut tree, &k, &v));
        self.under(tree, ok)
    }

    /// Adds a JSON object body.
    pub fn with_json(self, body: serde_json::Map<String, serde_json::Value>) -> Params {
        let tree = body.into_iter().map(|(k, v)| (k, Param::from_json(v))).collect();
        self.under(tree, true)
    }

    /// `request_parameters.merge(query_parameters)`: a query key replaces
    /// the body's whole value.
    fn under(mut self, mut body: Vec<(String, Param)>, ok: bool) -> Params {
        for (k, v) in std::mem::take(&mut self.tree) {
            match body.iter_mut().find(|(b, _)| *b == k) {
                Some(slot) => slot.1 = v,
                None => body.push((k, v)),
            }
        }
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
        let mut at = self.tree.iter().find(|(k, _)| *k == segs[0]).map(|(_, v)| v)?;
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

/// Rack's `normalize_params` for one form pair. False when Rack would raise.
fn rack_insert(tree: &mut Vec<(String, Param)>, key: &str, value: &str) -> bool {
    match segments(key) {
        Some(segs) if segs[0].is_empty() => true,
        Some(segs) => insert(tree, &segs, value),
        None => false,
    }
}

fn insert(hash: &mut Vec<(String, Param)>, segs: &[&str], value: &str) -> bool {
    let (k, rest) = (segs[0], &segs[1..]);
    let slot = match hash.iter().position(|(h, _)| h == k) {
        Some(i) => &mut hash[i].1,
        None => {
            let fresh = match rest.first() {
                None => Param::Null,
                Some(&"") => Param::List(vec![]),
                Some(_) => Param::Hash(vec![]),
            };
            hash.push((k.to_string(), fresh));
            &mut hash.last_mut().expect("pushed").1
        }
    };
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
                    let mut h = Vec::new();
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
fn has_path(hash: &[(String, Param)], segs: &[&str]) -> bool {
    if segs.iter().any(|s| s.is_empty()) {
        return false;
    }
    let Some(mut at) = hash.iter().find(|(k, _)| k == segs[0]).map(|(_, v)| v) else {
        return false;
    };
    for s in &segs[1..] {
        match at.get(s) {
            Some(v) => at = v,
            None => return false,
        }
    }
    true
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
}
