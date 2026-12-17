use indexmap::IndexMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct DetailBlock {
    pub title: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PermDoc {
    pub label: String,
    pub details: Option<Vec<DetailBlock>>,
    pub considerations: Option<Vec<DetailBlock>>,
}

#[derive(Clone, Debug)]
struct PermEntry {
    key: String,
    label: String,
    group: Option<String>,
    account_only: Option<String>,
    available_to: Vec<String>,
    true_for: Vec<String>,
    details: Option<Vec<DetailBlock>>,
    considerations: Option<Vec<DetailBlock>>,
}

#[derive(Clone, Debug)]
pub struct PermissionsData {
    groups: IndexMap<String, PermEntry>,
    permissions: IndexMap<String, PermEntry>,
}

const AVAILABLE_TO_ABBREVIATIONS: &[(&str, char)] = &[
    ("StudentEnrollment", 's'),
    ("TeacherEnrollment", 't'),
    ("TaEnrollment", 'a'),
    ("DesignerEnrollment", 'd'),
    ("ObserverEnrollment", 'o'),
];

impl PermissionsData {
    pub fn load(repo_root: &Path) -> Result<Self, String> {
        let groups_src =
            fs::read_to_string(repo_root.join("config/initializers/permissions_groups.rb"))
                .map_err(|e| e.to_string())?;
        let perms_src =
            fs::read_to_string(repo_root.join("config/initializers/permissions_registry.rb"))
                .map_err(|e| e.to_string())?;
        let groups = parse_perm_hash(&groups_src, "PERMISSION_GROUPS")?;
        let permissions = parse_perm_hash(&perms_src, "BASE_PERMISSIONS")?;
        Ok(Self {
            groups,
            permissions,
        })
    }

    pub fn details(&self) -> IndexMap<String, PermDoc> {
        let mut h: IndexMap<String, PermDoc> = IndexMap::new();
        for (k, info) in &self.permissions {
            if info.details.is_some() || info.considerations.is_some() {
                h.insert(
                    k.clone(),
                    PermDoc {
                        label: info.label.clone(),
                        details: info.details.clone(),
                        considerations: info.considerations.clone(),
                    },
                );
            }
        }
        for (k, info) in &self.groups {
            if info.details.is_some() || info.considerations.is_some() {
                h.insert(
                    k.clone(),
                    PermDoc {
                        label: info.label.clone(),
                        details: info.details.clone(),
                        considerations: info.considerations.clone(),
                    },
                );
            }
        }
        let mut pairs: Vec<(String, PermDoc)> = h.into_iter().collect();
        pairs.sort_by(|a, b| a.1.label.cmp(&b.1.label));
        pairs.into_iter().collect()
    }

    /// Mirrors `PermissionsMarkdownCreator.run(format)` where `format` is `"html"` or `"md"`.
    pub fn write_markdown_pages(&self, repo_root: &Path, format: &str) -> Result<(), String> {
        let out_dir = repo_root.join("doc/api/permissions/md/dynamic");
        fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

        let mut group_names_vec: Vec<(String, String)> = self
            .groups
            .iter()
            .map(|(k, g)| (k.clone(), g.label.clone()))
            .collect();
        group_names_vec.sort_by(|a, b| a.1.cmp(&b.1));
        let group_names: IndexMap<String, String> = group_names_vec.into_iter().collect();

        let mut account_raw = Vec::new();
        let mut course_raw = Vec::new();
        for (_, info) in &self.permissions {
            let is_account_only = info
                .available_to
                .iter()
                .all(|r| r == "AccountAdmin" || r == "AccountMembership");
            if is_account_only {
                if info.account_only.as_deref() != Some("site_admin") {
                    account_raw.push(info);
                }
            } else {
                course_raw.push(info);
            }
        }

        account_raw.sort_by(|a, b| {
            let ga = a
                .group
                .as_ref()
                .and_then(|g| group_names.get(g))
                .map(String::as_str)
                .unwrap_or("");
            let gb = b
                .group
                .as_ref()
                .and_then(|g| group_names.get(g))
                .map(String::as_str)
                .unwrap_or("");
            (ga, a.key.as_str()).cmp(&(gb, b.key.as_str()))
        });
        let mut account_perms: IndexMap<Option<String>, Vec<&PermEntry>> = IndexMap::new();
        for e in account_raw {
            account_perms.entry(e.group.clone()).or_default().push(e);
        }

        course_raw.sort_by(|a, b| {
            let ga = a
                .group
                .as_ref()
                .and_then(|g| group_names.get(g))
                .map(String::as_str)
                .unwrap_or("");
            let gb = b
                .group
                .as_ref()
                .and_then(|g| group_names.get(g))
                .map(String::as_str)
                .unwrap_or("");
            (ga, a.key.as_str()).cmp(&(gb, b.key.as_str()))
        });
        let mut course_perms: IndexMap<Option<String>, Vec<&PermEntry>> = IndexMap::new();
        for e in course_raw {
            course_perms.entry(e.group.clone()).or_default().push(e);
        }

        let details_hash = self.details();
        for (perm_or_group, info) in &details_hash {
            let rendered = render_permission_details(info);
            fs::write(
                out_dir.join(format!("permissions_{perm_or_group}.md")),
                rendered,
            )
            .map_err(|e| e.to_string())?;
        }

        let mut out = String::from(
            "Permissions\n\
==============\n\
\n\
This document lists permissions that can be granted to account- and course-level roles in Canvas.\n\
\n\
## For Account-level roles only\n\
\n",
        );

        for (perm_group, perms) in &account_perms {
            out.push('\n');
            if let Some(g) = perm_group {
                let gname = group_names.get(g).map(String::as_str).unwrap_or("");
                let linked = if details_hash.contains_key(g) {
                    format!("[{gname}](file.permissions_{g}.{format})")
                } else {
                    gname.to_string()
                };
                out.push_str(&format!(" \n### {linked}\n \n"));
            } else {
                out.push_str(" \n");
            }
            out.push_str("| Key | Permission |\n|-----|------------| ");
            for perm in perms {
                let linked = if details_hash.contains_key(&perm.key) {
                    format!("[{}](file.permissions_{}.{format})", perm.label, perm.key)
                } else {
                    perm.label.clone()
                };
                out.push_str(&format!("\n| `{}` | {linked} | ", perm.key));
            }
            out.push('\n');
        }

        out.push_str(
            "\n\n\
## For both Account-level and Course-level roles\n\
\n\
\x20Note: Applicable enrollment types for course-level roles are given in brackets:\n\
\x20  S = student, T = teacher (instructor), A = TA, D = designer, O = observer.\n\
\x20  Lower-case letters indicate permissions that are off by default.\n\
\x20  A missing letter indicates the permission cannot be enabled for the role\n\
\x20  or any derived custom roles.\n\
\n",
        );

        for (perm_group, perms) in &course_perms {
            out.push('\n');
            if let Some(g) = perm_group {
                let gname = group_names.get(g).map(String::as_str).unwrap_or("");
                let linked = if details_hash.contains_key(g) {
                    format!("[{gname}](file.permissions_{g}.{format})")
                } else {
                    gname.to_string()
                };
                out.push_str(&format!("  \n### {linked}\n  \n"));
            } else {
                out.push_str("  \n");
            }
            out.push_str("| Key | Available To | Permission |\n|-----|--------------|------------|  ");
            for perm in perms {
                let avail = available_defaults(perm);
                let linked = if details_hash.contains_key(&perm.key) {
                    format!("[{}](file.permissions_{}.{format})", perm.label, perm.key)
                } else {
                    perm.label.clone()
                };
                out.push_str(&format!("\n| `{}` | `{avail}` | {linked} | ", perm.key));
            }
            out.push('\n');
        }

        out.push('\n');
        fs::write(out_dir.join("permissions.md"), out).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn available_defaults(info: &PermEntry) -> String {
    let mut s = String::with_capacity(5);
    for &(role, abbr) in AVAILABLE_TO_ABBREVIATIONS {
        if info.true_for.iter().any(|r| r == role) {
            s.push(abbr.to_ascii_uppercase());
        } else if info.available_to.iter().any(|r| r == role) {
            s.push(abbr);
        } else {
            s.push(' ');
        }
    }
    s
}

fn render_permission_details(info: &PermDoc) -> String {
    let mut out = String::new();
    out.push_str(&info.label);
    out.push_str("\n======\n\n");
    if let Some(details) = &info.details {
        if !details.is_empty() {
            out.push_str("\n## What it Does\n");
            for block in details {
                out.push('\n');
                if let Some(title) = &block.title {
                    out.push_str(&format!("\n### {title}\n"));
                }
                out.push('\n');
                if let Some(desc) = &block.description {
                    out.push_str(&format!("\n{desc}\n"));
                }
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out.push_str("\n\n");
    if let Some(considerations) = &info.considerations {
        if !considerations.is_empty() {
            out.push_str("\n## Additional Considerations\n");
            for block in considerations {
                out.push('\n');
                if let Some(title) = &block.title {
                    out.push_str(&format!("\n### {title}\n"));
                }
                out.push('\n');
                if let Some(desc) = &block.description {
                    out.push_str(&format!("\n{desc}\n"));
                }
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out.push('\n');
    out
}

// ============================================================================
// Lightweight parser for PERMISSION_GROUPS / BASE_PERMISSIONS Ruby hash literal
// ============================================================================

#[derive(Clone, Debug)]
enum RVal {
    Str(String),
    Sym(String),
    Arr(Vec<RVal>),
    Hash(IndexMap<String, RVal>),
    Other,
}

impl RVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            RVal::Str(s) | RVal::Sym(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

fn parse_perm_hash(src: &str, const_name: &str) -> Result<IndexMap<String, PermEntry>, String> {
    let marker = format!("{const_name} = {{");
    let start = src
        .find(&marker)
        .ok_or_else(|| format!("could not find `{marker}`"))?
        + const_name.len()
        + 3; // points to '{'
    let mut p = PermParser { s: src, pos: start };
    let root = p
        .parse_hash()
        .ok_or_else(|| format!("failed to parse {const_name}"))?;
    let mut out = IndexMap::new();
    for (key, val) in root {
        let RVal::Hash(map) = val else { continue };
        let label = map
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let group = map.get("group").and_then(|v| v.as_str()).map(str::to_string);
        let account_only = map
            .get("account_only")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let available_to = extract_str_vec(map.get("available_to"));
        let true_for = extract_str_vec(map.get("true_for"));
        let details = first_detail_list(&map, &["account_details", "course_details", "details"]);
        let considerations = first_detail_list(
            &map,
            &[
                "account_considerations",
                "course_considerations",
                "considerations",
            ],
        );
        out.insert(
            key.clone(),
            PermEntry {
                key,
                label,
                group,
                account_only,
                available_to,
                true_for,
                details,
                considerations,
            },
        );
    }
    Ok(out)
}

fn extract_str_vec(v: Option<&RVal>) -> Vec<String> {
    match v {
        Some(RVal::Arr(items)) => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn first_detail_list(map: &IndexMap<String, RVal>, keys: &[&str]) -> Option<Vec<DetailBlock>> {
    for &k in keys {
        if let Some(RVal::Arr(items)) = map.get(k) {
            if !items.is_empty() {
                let mut blocks = Vec::new();
                for item in items {
                    if let RVal::Hash(h) = item {
                        blocks.push(DetailBlock {
                            title: h.get("title").and_then(|v| v.as_str()).map(str::to_string),
                            description: h
                                .get("description")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                        });
                    }
                }
                return Some(blocks);
            }
        }
    }
    None
}

struct PermParser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> PermParser<'a> {
    fn skip_ws(&mut self) {
        let bytes = self.s.as_bytes();
        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                b'#' => {
                    while self.pos < bytes.len() && bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.pos).copied()
    }

    fn parse_hash(&mut self) -> Option<IndexMap<String, RVal>> {
        self.skip_ws();
        if self.peek() != Some(b'{') {
            return None;
        }
        self.pos += 1;
        let mut map = IndexMap::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = match self.peek()? {
                b'"' | b'\'' => {
                    let s = self.parse_string()?;
                    self.skip_ws();
                    if self.s[self.pos..].starts_with("=>") {
                        self.pos += 2;
                    } else if self.peek() == Some(b':') {
                        self.pos += 1;
                    }
                    s
                }
                b':' => {
                    self.pos += 1;
                    let s = self.parse_ident()?;
                    self.skip_ws();
                    if self.s[self.pos..].starts_with("=>") {
                        self.pos += 2;
                    }
                    s
                }
                _ => {
                    let s = self.parse_ident()?;
                    self.skip_ws();
                    if self.peek() == Some(b':') {
                        self.pos += 1;
                    } else if self.s[self.pos..].starts_with("=>") {
                        self.pos += 2;
                    }
                    s
                }
            };
            let val = self.parse_val()?;
            map.insert(key, val);
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Some(map)
    }

    fn parse_val(&mut self) -> Option<RVal> {
        self.skip_ws();
        let rest = &self.s[self.pos..];
        // Stabby lambda `-> { I18n.t("...") }` or `->(x) { ... }`
        if rest.starts_with("->") {
            self.pos += 2;
            self.skip_ws();
            if self.peek() == Some(b'(') {
                self.skip_balanced(b'(', b')');
                self.skip_ws();
            }
            if self.peek() == Some(b'{') {
                let start = self.pos;
                self.skip_balanced(b'{', b'}');
                let body = &self.s[start + 1..self.pos - 1];
                if let Some(s) = extract_i18n_string(body) {
                    return Some(RVal::Str(s));
                }
                return Some(RVal::Other);
            }
            return Some(RVal::Other);
        }
        // `%w[...]` or `%i[...]`
        if rest.starts_with("%w") || rest.starts_with("%W") || rest.starts_with("%i") || rest.starts_with("%I") {
            self.pos += 2;
            let open = self.peek()?;
            let close = match open {
                b'[' => b']',
                b'(' => b')',
                b'{' => b'}',
                other => other,
            };
            self.pos += 1;
            let start = self.pos;
            while self.pos < self.s.len() && self.s.as_bytes()[self.pos] != close {
                self.pos += 1;
            }
            let inner = &self.s[start..self.pos];
            if self.pos < self.s.len() {
                self.pos += 1;
            }
            let arr = inner
                .split_whitespace()
                .map(|w| RVal::Str(w.to_string()))
                .collect();
            return Some(RVal::Arr(arr));
        }
        match self.peek()? {
            b'{' => self.parse_hash().map(RVal::Hash),
            b'[' => {
                self.pos += 1;
                let mut arr = Vec::new();
                loop {
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        break;
                    }
                    arr.push(self.parse_val()?);
                    self.skip_ws();
                    if self.peek() == Some(b',') {
                        self.pos += 1;
                    }
                }
                Some(RVal::Arr(arr))
            }
            b'"' | b'\'' => self.parse_string().map(RVal::Str),
            b':' => {
                self.pos += 1;
                self.parse_ident().map(RVal::Sym)
            }
            _ => {
                // Skip arbitrary expression until `,`, `}`, or `]` at depth 0
                let mut depth = 0usize;
                while self.pos < self.s.len() {
                    let b = self.s.as_bytes()[self.pos];
                    if b == b'"' || b == b'\'' {
                        let _ = self.parse_string();
                        continue;
                    }
                    match b {
                        b'(' | b'[' | b'{' => {
                            depth += 1;
                            self.pos += 1;
                        }
                        b')' | b']' | b'}' => {
                            if depth == 0 {
                                break;
                            }
                            depth -= 1;
                            self.pos += 1;
                        }
                        b',' if depth == 0 => break,
                        _ => self.pos += 1,
                    }
                }
                Some(RVal::Other)
            }
        }
    }

    fn skip_balanced(&mut self, open: u8, close: u8) {
        let bytes = self.s.as_bytes();
        if self.pos >= bytes.len() || bytes[self.pos] != open {
            return;
        }
        let mut depth = 0usize;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if b == b'"' || b == b'\'' {
                let _ = self.parse_string();
                continue;
            }
            if b == b'#' {
                while self.pos < bytes.len() && bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if b == open {
                depth += 1;
            } else if b == close {
                depth -= 1;
                self.pos += 1;
                if depth == 0 {
                    return;
                }
                continue;
            }
            self.pos += 1;
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        let q = self.peek()?;
        self.pos += 1;
        let bytes = self.s.as_bytes();
        let mut out = String::new();
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if b == b'\\' && self.pos + 1 < bytes.len() {
                let next = bytes[self.pos + 1];
                if q == b'"' {
                    match next {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'\\' => out.push('\\'),
                        b'"' => out.push('"'),
                        b'\'' => out.push('\''),
                        other => {
                            out.push('\\');
                            out.push(other as char);
                        }
                    }
                } else if next == b'\\' || next == b'\'' {
                    out.push(next as char);
                } else {
                    out.push('\\');
                    out.push(next as char);
                }
                self.pos += 2;
            } else if b == q {
                self.pos += 1;
                // Handle Ruby implicit string concatenation `"a" \`\n `"b"`
                let saved = self.pos;
                self.skip_ws();
                if self.peek() == Some(b'\\') {
                    self.pos += 1;
                    self.skip_ws();
                }
                if self.peek() == Some(b'"') || self.peek() == Some(b'\'') {
                    if let Some(next_s) = self.parse_string() {
                        out.push_str(&next_s);
                    }
                } else {
                    self.pos = saved;
                }
                return Some(out);
            } else {
                let ch = self.s[self.pos..].chars().next()?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        None
    }

    fn parse_ident(&mut self) -> Option<String> {
        let start = self.pos;
        let bytes = self.s.as_bytes();
        while self.pos < bytes.len()
            && (bytes[self.pos].is_ascii_alphanumeric() || bytes[self.pos] == b'_')
        {
            self.pos += 1;
        }
        if self.pos == start {
            None
        } else {
            Some(self.s[start..self.pos].to_string())
        }
    }
}

fn extract_i18n_string(body: &str) -> Option<String> {
    let idx = body.find("I18n.t(")?;
    let after = &body[idx + "I18n.t(".len()..];
    let mut p = PermParser { s: after, pos: 0 };
    p.skip_ws();
    let first = if p.peek() == Some(b':') {
        p.pos += 1;
        let _ = p.parse_ident();
        p.skip_ws();
        if p.peek() == Some(b',') {
            p.pos += 1;
        }
        p.skip_ws();
        p.parse_string()?
    } else {
        let s1 = p.parse_string()?;
        p.skip_ws();
        if p.peek() == Some(b',') {
            p.pos += 1;
            p.skip_ws();
            if matches!(p.peek(), Some(b'"' | b'\'')) {
                return p.parse_string();
            }
        }
        s1
    };
    Some(first)
}
