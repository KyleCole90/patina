//! Rails `params` as the API reads them: query string plus form body, Rack
//! style (`a=1&a=2` keeps the last, `a[]=1&a[]=2` is a list).

use super::paginate::ruby_to_i;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Params {
    /// Raw pairs in order: query first, then body.
    pairs: Vec<(String, String)>,
    /// How many pairs came from the query string (`request.query_parameters`).
    from_query: usize,
}

impl Params {
    pub fn from_query(query: &str) -> Params {
        let pairs: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let from_query = pairs.len();
        Params { pairs, from_query }
    }

    /// Adds an `application/x-www-form-urlencoded` body.
    pub fn with_form(mut self, body: &[u8]) -> Params {
        self.pairs.extend(form_urlencoded::parse(body).map(|(k, v)| (k.into_owned(), v.into_owned())));
        self
    }

    /// Every pair, query first, for a handler that reads nested keys.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// `params[name]` for a scalar: the last value given.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.pairs.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Every raw pair, query first, for params with nested (`a[][b]`) keys.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// `params.key?(name)`: a pair named `name` or nested under it.
    pub fn has(&self, name: &str) -> bool {
        self.pairs.iter().any(|(k, _)| k == name || k.strip_prefix(name).is_some_and(|r| r.starts_with('[')))
    }

    /// `params[name]` for a `name[]=` list.
    pub fn list(&self, name: &str) -> Vec<&str> {
        let key = format!("{name}[]");
        self.pairs.iter().filter(|(k, _)| *k == key).map(|(_, v)| v.as_str()).collect()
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
        let query = &self.pairs[..self.from_query];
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
}
