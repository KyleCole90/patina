//! `request.path_parameters[:controller]` / `[:action]` for a request, read
//! from `docs/route-actions.tsv` (the Rails routes the check suite reaches).
//! `None` for a route the table doesn't list.

use std::sync::OnceLock;

const TSV: &str = include_str!("../../../docs/route-actions.tsv");

struct Route {
    method: &'static str,
    segments: Vec<&'static str>,
    controller: &'static str,
    action: &'static str,
}

fn table() -> &'static [Route] {
    static TABLE: OnceLock<Vec<Route>> = OnceLock::new();
    TABLE.get_or_init(|| {
        TSV.lines()
            .skip(1)
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (method, path, ca) = (f.next()?, f.next()?, f.next()?);
                let (controller, action) = ca.split_once('#')?;
                let path = path.split('(').next()?;
                Some(Route { method, segments: path.trim_matches('/').split('/').collect(), controller, action })
            })
            .collect()
    })
}

/// The (controller, action) whose route matches; literal segments beat
/// dynamic ones, as Rails' routes list the specific route first.
pub(crate) fn find(method: &str, path: &str) -> Option<(&'static str, &'static str)> {
    let path = path.strip_suffix(".json").unwrap_or(path);
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    table()
        .iter()
        .filter(|r| r.method == method)
        .filter_map(|r| {
            let glob = r.segments.last().is_some_and(|s| s.starts_with('*'));
            if !glob && r.segments.len() != segs.len() || glob && segs.len() < r.segments.len() {
                return None;
            }
            let mut literals = 0;
            for (p, s) in r.segments.iter().zip(&segs) {
                if p.starts_with('*') {
                    break;
                }
                if p.starts_with(':') {
                    if s.is_empty() {
                        return None;
                    }
                } else if p == s {
                    literals += 1;
                } else {
                    return None;
                }
            }
            Some((literals, r))
        })
        .max_by_key(|(l, _)| *l)
        .map(|(_, r)| (r.controller, r.action))
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_rails_actions() {
        assert_eq!(super::find("GET", "/api/v1/courses"), Some(("courses", "index")));
        assert_eq!(super::find("GET", "/api/v1/release_notes/unread_count"), Some(("release_notes", "unread_count")));
        assert_eq!(super::find("GET", "/api/v1/nope/nothing/here"), None);
    }
}
