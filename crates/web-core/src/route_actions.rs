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

/// Rails has both GET jobs2/:bucket and GET jobs2/:id. Only the
/// four bucket names select #list, all other segments use #lookup.
pub fn jobs_list_segment(segment: &str) -> bool {
    canvas_db::sis_jobs_rows::Bucket::parse(segment).is_some()
}

/// The (controller, action) whose route matches; literal segments beat
/// dynamic ones across both tables (ties prefer the suite table), as Rails'
/// routes list the specific route first.
pub fn find(method: &str, path: &str) -> Option<(&'static str, &'static str)> {
    route(method, path).map(|(r, _)| (r.controller, r.action))
}

/// [`find`] with the route's dynamic segments (`request.path_parameters`
/// without `controller`/`action`): `("course_id", "1")`.
pub fn find_with_params(method: &str, path: &str) -> Option<(&'static str, &'static str, Vec<(&'static str, String)>)> {
    let (r, segs) = route(method, path)?;
    let params = r
        .segments
        .iter()
        .zip(&segs)
        .filter_map(|(p, s)| {
            let (prefix, name) = p.split_once(':')?;
            Some((name, s[prefix.len()..].to_string()))
        })
        .collect();
    Some((r.controller, r.action, params))
}

fn route(method: &str, path: &str) -> Option<(&'static Route, Vec<String>)> {
    let path = path.strip_suffix(".json").or_else(|| path.strip_suffix(".zip")).unwrap_or(path);
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let [suite, full] = tables();
    let r = match (find_in(suite, method, &segs), find_in(full, method, &segs)) {
        (Some((ls, rs)), Some((lf, rf))) => if lf > ls { rf } else { rs },
        (Some((_, rs)), None) => rs,
        (None, Some((_, rf))) => rf,
        (None, None) => return None,
    };
    Some((r, segs.into_iter().map(str::to_string).collect()))
}

fn find_in(
    table: &'static [Route],
    method: &str,
    segs: &[&str],
) -> Option<(usize, &'static Route)> {
    table
        .iter()
        .filter(|r| r.method == method)
        .filter_map(|r| {
            let glob = r.segments.last().is_some_and(|s| s.starts_with('*'));
            if !glob && r.segments.len() != segs.len() || glob && segs.len() < r.segments.len() {
                return None;
            }
            if r.controller == "jobs_v2" && r.action == "lookup" && segs.last().is_some_and(|s| jobs_list_segment(s)) {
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
            Some((literals, r))
        })
        .max_by_key(|(l, _)| *l)
}

/// Whether some Rails route, of any verb, could match `path` (`GET`'s
/// routing 404 needs none to). Permissive: a dynamic segment takes any
/// characters but `/`, a glob anything, `(...)` is optional, and a format
/// extension may follow, so a route with a constraint still counts.
pub fn rails_routes_any(path: &str) -> bool {
    // one small regex per route: a `RegexSet` of all of them is over the
    // regex crate's size limit
    static ROUTES: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let routes = ROUTES.get_or_init(|| {
        let paths: std::collections::BTreeSet<&str> = [TSV, ALL]
            .into_iter()
            .flat_map(|t| t.lines().skip(1).filter_map(|l| l.split('\t').nth(1)))
            // `config/routes.rb`'s one route with no controller:
            // `redirect("/courses/%{course_id}/gradebook")`
            .chain(["/courses/:course_id/gradebook2"])
            .collect();
        paths.into_iter().map(|p| regex::Regex::new(&path_pattern(p)).expect("route pattern")).collect()
    });
    // `Journey::Router::Utils.normalize_path`: squeezed slashes, no trailing one
    let mut norm = String::from("/");
    norm.push_str(&path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"));
    routes.iter().any(|r| r.is_match(&norm))
}

fn path_pattern(path: &str) -> String {
    let mut re = String::from("^");
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => re.push_str("(?:"),
            ')' => re.push_str(")?"),
            ':' | '*' => {
                while chars.next_if(|n| n.is_ascii_alphanumeric() || *n == '_').is_some() {}
                re.push_str(if c == ':' { "[^/]+" } else { ".+" });
            }
            c => re.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    re.push_str(r"(?:\.[^/]+)?/?$");
    re
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_rails_actions() {
        assert_eq!(super::find("GET", "/api/v1/courses"), Some(("courses", "index")));
        assert_eq!(super::find("GET", "/api/v1/release_notes/unread_count"), Some(("release_notes", "unread_count")));
        assert_eq!(super::find("GET", "/api/v1/nope/nothing/here"), None);
        assert_eq!(super::find("GET", "/eportfolios/1/export.zip"), Some(("eportfolios", "export")));
        assert_eq!(
            super::find("POST", "/api/v1/groups/1/discussion_topics/4/entries"),
            Some(("discussion_topics_api", "add_entry"))
        );
        assert_eq!(
            super::find("DELETE", "/api/v1/users/self/communication_channels/push"),
            Some(("communication_channels", "delete_push_token"))
        );
    }

    #[test]
    fn rails_routes_any() {
        for routed in [
            "/",
            "/dashboard",
            "/courses/1",
            "/courses/1.json",
            "/courses//1/",
            "/courses/1/settings/a/b",
            "/courses/1/gradebook2",
            "/users/1/files/apagethatdoesnotexist",
            "/feeds/calendars/abc.ics",
            "/api/v1/courses/1/folders/by_path/a/b",
        ] {
            assert!(super::rails_routes_any(routed), "{routed}");
        }
        for unrouted in ["/dashbo", "/apagethatdoesnotexist", "/courses/1/nope/2", "/api/v1/nope"] {
            assert!(!super::rails_routes_any(unrouted), "{unrouted}");
        }
    }
}
