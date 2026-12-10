//! `request.path_parameters[:controller]` / `[:action]` for a request, read
//! from `docs/route-actions.tsv` (the Rails routes the check suite reaches).
//! A route the suite never reached falls back to the full Rails route list
//! (`oracle/route-coverage.tsv`); `None` for a route neither lists.

use std::sync::OnceLock;

const TSV: &str = include_str!("../../../docs/route-actions.tsv");
const ALL: &str = include_str!("../../../oracle/route-coverage.tsv");

struct Route {
    method: &'static str,
    segments: Vec<&'static str>,
    controller: &'static str,
    action: &'static str,
}

fn parse(tsv: &'static str) -> Vec<Route> {
    tsv.lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (method, path, ca) = (f.next()?, f.next()?, f.next()?);
            let (controller, action) = ca.split_once('#')?;
            let path = path.split('(').next()?;
            Some(Route {
                method,
                segments: path.trim_matches('/').split('/').collect(),
                controller,
                action,
            })
        })
        .collect()
}

fn tables() -> [&'static [Route]; 2] {
    static SUITE: OnceLock<Vec<Route>> = OnceLock::new();
    static FULL: OnceLock<Vec<Route>> = OnceLock::new();
    [
        SUITE.get_or_init(|| parse(TSV)),
        FULL.get_or_init(|| parse(ALL)),
    ]
}

/// The (controller, action) whose route matches; literal segments beat
/// dynamic ones across both tables (ties prefer the suite table), as Rails'
/// routes list the specific route first.
pub(crate) fn find(method: &str, path: &str) -> Option<(&'static str, &'static str)> {
    let path = path.strip_suffix(".json").unwrap_or(path);
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let [suite, full] = tables();
    match (find_in(suite, method, &segs), find_in(full, method, &segs)) {
        (Some((ls, rs)), Some((lf, rf))) => Some(if lf > ls { rf } else { rs }),
        (Some((_, rs)), None) => Some(rs),
        (None, Some((_, rf))) => Some(rf),
        (None, None) => None,
    }
}

fn find_in(
    table: &'static [Route],
    method: &str,
    segs: &[&str],
) -> Option<(usize, (&'static str, &'static str))> {
    table
        .iter()
        .filter(|r| r.method == method)
        .filter_map(|r| {
            let glob = r.segments.last().is_some_and(|s| s.starts_with('*'));
            if !glob && r.segments.len() != segs.len() || glob && segs.len() < r.segments.len() {
                return None;
            }
            let mut literals = 0;
            for (p, s) in r.segments.iter().zip(segs) {
                if p.starts_with('*') {
                    break;
                }
                if let Some((prefix, _)) = p.split_once(':') {
                    if !s.starts_with(prefix) || s.len() <= prefix.len() {
                        return None;
                    }
                } else if p == s {
                    literals += 1;
                } else {
                    return None;
                }
            }
            Some((literals, (r.controller, r.action)))
        })
        .max_by_key(|(l, _)| *l)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_rails_actions() {
        assert_eq!(super::find("GET", "/api/v1/courses"), Some(("courses", "index")));
        assert_eq!(super::find("GET", "/api/v1/release_notes/unread_count"), Some(("release_notes", "unread_count")));
        assert_eq!(super::find("GET", "/api/v1/nope/nothing/here"), None);
        assert_eq!(
            super::find("POST", "/api/v1/groups/1/discussion_topics/4/entries"),
            Some(("discussion_topics_api", "add_entry"))
        );
        assert_eq!(
            super::find("DELETE", "/api/v1/users/self/communication_channels/push"),
            Some(("communication_channels", "delete_push_token"))
        );
    }
}
