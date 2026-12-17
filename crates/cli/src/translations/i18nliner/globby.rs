//! Exact port of `globby-0.1.2` file selection and `.i18nignore` filtering.
use crate::Result;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Clone, Debug)]
pub struct GlObject {
    pub files: Vec<String>,
    pub dirs: Vec<String>,
}

impl GlObject {
    /// Mirrors `Globby::GlObject.all`: `Dir.glob('**/*', File::FNM_DOTMATCH)`
    /// rejecting `.` and `..`, partitioning files/symlinks vs directories (with trailing `/`).
    pub fn scan(base: &Path) -> Result<Self> {
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        walk(base, "", &mut files, &mut dirs)?;
        files.sort();
        dirs.sort();
        Ok(Self { files, dirs })
    }
}

fn walk(dir: &Path, rel: &str, files: &mut Vec<String>, dirs: &mut Vec<String>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };
        if name == "." || name == ".." {
            continue;
        }
        let child_rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let meta = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        // Ruby's `Dir.glob('**/*', File::FNM_DOTMATCH)` does NOT descend into symlinked dirs
        // and `File.file?(f) || File.symlink?(f)` puts symlinks into `files`.
        if meta.is_symlink() || meta.is_file() {
            files.push(child_rel);
        } else if meta.is_dir() {
            dirs.push(format!("{child_rel}/"));
            walk(&entry.path(), &child_rel, files, dirs)?;
        }
    }
    Ok(())
}

#[derive(Debug)]
struct GlobPattern {
    inverse: bool,
    directory_only: bool,
    exact_match: bool,
    anchored: bool,
    tokens: Vec<GlobTok>,
}

#[derive(Debug)]
enum GlobTok {
    Lit(String),
    AnyChar, // ? -> [^/]
    Star {
        non_empty: bool,
    }, // * -> [^/]* or [^/]+ after '/'
    RecSlash, // /**/ -> /(.+/)?
    RecEnd,  // /** -> /.*
    Bracket {
        negated: bool,
        chars: Vec<BracketItem>,
    },
}

#[derive(Debug)]
enum BracketItem {
    Single(char),
    Range(char, char),
}

impl GlobPattern {
    fn parse(raw: &str) -> Self {
        let mut p = raw.to_string();
        let inverse = if let Some(rest) = p.strip_prefix('!') {
            p = rest.to_string();
            true
        } else {
            false
        };
        // pattern.sub!(/\A\/?(\*\*\/)+/, '')
        if let Some(rest) = p.strip_prefix('/') {
            if rest.starts_with("**/") {
                p = rest.to_string();
            }
        }
        while let Some(rest) = p.strip_prefix("**/") {
            p = rest.to_string();
        }
        // pattern.sub!(/(\/\*\*)+\/\*\z/, '/**')
        if p.ends_with("/**/*") {
            while p.ends_with("/**/*") {
                let new_len = p.len() - 2;
                p.truncate(new_len);
            }
        }

        let directory_only = p.ends_with('/');
        let exact_match = p.starts_with('/') && !p.contains('*') && !p.contains('?');
        let anchored = if let Some(rest) = p.strip_prefix('/') {
            p = rest.to_string();
            true
        } else {
            false
        };

        let mut tokens = Vec::new();
        let bytes = p.as_bytes();
        let mut i = 0;
        let mut prev_ended_with_slash = false;

        while i < bytes.len() {
            if p[i..].starts_with("/**/") {
                tokens.push(GlobTok::RecSlash);
                i += 4;
                prev_ended_with_slash = true;
            } else if &p[i..] == "/**" {
                tokens.push(GlobTok::RecEnd);
                i += 3;
                prev_ended_with_slash = false;
            } else if bytes[i] == b'\\' && i + 1 < bytes.len() {
                let ch = p[i + 1..].chars().next().unwrap();
                push_lit(&mut tokens, ch);
                prev_ended_with_slash = ch == '/';
                i += 1 + ch.len_utf8();
            } else if bytes[i] == b'['
                && let Some((tok, next_i)) = parse_bracket(&p, i)
            {
                tokens.push(tok);
                prev_ended_with_slash = false;
                i = next_i;
            } else if bytes[i] == b'?' {
                tokens.push(GlobTok::AnyChar);
                prev_ended_with_slash = false;
                i += 1;
            } else if bytes[i] == b'*' {
                tokens.push(GlobTok::Star {
                    non_empty: prev_ended_with_slash,
                });
                prev_ended_with_slash = false;
                i += 1;
            } else {
                let ch = p[i..].chars().next().unwrap();
                push_lit(&mut tokens, ch);
                prev_ended_with_slash = ch == '/';
                i += ch.len_utf8();
            }
        }

        Self {
            inverse,
            directory_only,
            exact_match,
            anchored,
            tokens,
        }
    }

    fn matches(&self, path: &str) -> bool {
        let mut targets: Vec<&str> = vec![path];
        if !self.directory_only
            && !matches!(self.tokens.last(), Some(GlobTok::RecEnd))
            && let Some(stripped) = path.strip_suffix('/')
        {
            targets.push(stripped);
        }
        for target in targets {
            if self.anchored {
                if match_tokens(&self.tokens, target) {
                    return true;
                }
            } else {
                // (\A|/)
                if match_tokens(&self.tokens, target) {
                    return true;
                }
                for (idx, b) in target.bytes().enumerate() {
                    if b == b'/' && match_tokens(&self.tokens, &target[idx + 1..]) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn push_lit(tokens: &mut Vec<GlobTok>, ch: char) {
    if let Some(GlobTok::Lit(s)) = tokens.last_mut() {
        s.push(ch);
    } else {
        tokens.push(GlobTok::Lit(ch.to_string()));
    }
}

fn parse_bracket(s: &str, start: usize) -> Option<(GlobTok, usize)> {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return None;
    }
    let negated = if bytes[i] == b'!' || bytes[i] == b'^' {
        i += 1;
        true
    } else {
        false
    };
    let mut items = Vec::new();
    let mut first = true;
    while i < bytes.len() {
        if bytes[i] == b']' && !first {
            return Some((
                GlobTok::Bracket {
                    negated,
                    chars: items,
                },
                i + 1,
            ));
        }
        if bytes[i] == b'/' {
            return None;
        }
        first = false;
        let ch = s[i..].chars().next().unwrap();
        i += ch.len_utf8();
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] != b']' && bytes[i + 1] != b'/' {
            let end_ch = s[i + 1..].chars().next().unwrap();
            items.push(BracketItem::Range(ch, end_ch));
            i += 1 + end_ch.len_utf8();
        } else {
            items.push(BracketItem::Single(ch));
        }
    }
    None
}

fn match_tokens(tokens: &[GlobTok], s: &str) -> bool {
    if tokens.is_empty() {
        return s.is_empty();
    }
    match &tokens[0] {
        GlobTok::Lit(lit) => s
            .strip_prefix(lit.as_str())
            .is_some_and(|rest| match_tokens(&tokens[1..], rest)),
        GlobTok::AnyChar => {
            let Some(ch) = s.chars().next() else {
                return false;
            };
            ch != '/' && match_tokens(&tokens[1..], &s[ch.len_utf8()..])
        }
        GlobTok::Star { non_empty } => {
            let max = s.find('/').unwrap_or(s.len());
            let mut offsets: Vec<usize> = s[..max].char_indices().map(|(i, _)| i).collect();
            offsets.push(max);
            for off in offsets {
                if *non_empty && off == 0 {
                    continue;
                }
                if match_tokens(&tokens[1..], &s[off..]) {
                    return true;
                }
            }
            false
        }
        GlobTok::RecSlash => {
            // /(.+/)?
            let Some(rest) = s.strip_prefix('/') else {
                return false;
            };
            if match_tokens(&tokens[1..], rest) {
                return true;
            }
            for (idx, b) in rest.bytes().enumerate() {
                if b == b'/' && idx > 0 && match_tokens(&tokens[1..], &rest[idx + 1..]) {
                    return true;
                }
            }
            false
        }
        GlobTok::RecEnd => {
            // /.* (at end of pattern)
            if let Some(rest) = s.strip_prefix('/') {
                if tokens.len() == 1 {
                    return true;
                }
                for (i, _) in rest.char_indices() {
                    if match_tokens(&tokens[1..], &rest[i..]) {
                        return true;
                    }
                }
                match_tokens(&tokens[1..], "")
            } else {
                false
            }
        }
        GlobTok::Bracket { negated, chars } => {
            let Some(ch) = s.chars().next() else {
                return false;
            };
            if ch == '/' {
                return false;
            }
            let in_set = chars.iter().any(|item| match item {
                BracketItem::Single(c) => *c == ch,
                BracketItem::Range(a, b) => ch >= *a && ch <= *b,
            });
            (in_set != *negated) && match_tokens(&tokens[1..], &s[ch.len_utf8()..])
        }
    }
}

pub fn select(patterns: &[String], source: &GlObject) -> Vec<String> {
    let mut res_files: BTreeSet<String> = BTreeSet::new();
    let mut res_dirs: BTreeSet<String> = BTreeSet::new();

    eval_patterns(patterns, source, &mut res_files, &mut res_dirs);

    if !res_dirs.is_empty() {
        let dir_patterns: Vec<String> = res_dirs.iter().map(|d| format!("/{d}**")).collect();
        let files_only = GlObject {
            files: source.files.clone(),
            dirs: Vec::new(),
        };
        let mut dummy_dirs = BTreeSet::new();
        eval_patterns(&dir_patterns, &files_only, &mut res_files, &mut dummy_dirs);
    }

    res_files.into_iter().collect()
}

pub fn reject(patterns: &[String], files: &[String], dirs: &[String]) -> Vec<String> {
    let source = GlObject {
        files: files.to_vec(),
        dirs: dirs.to_vec(),
    };
    let rejected: BTreeSet<String> = select(patterns, &source).into_iter().collect();
    files
        .iter()
        .filter(|f| !rejected.contains(*f))
        .cloned()
        .collect()
}

fn eval_patterns(
    patterns: &[String],
    source: &GlObject,
    res_files: &mut BTreeSet<String>,
    res_dirs: &mut BTreeSet<String>,
) {
    for pattern in patterns {
        if pattern.is_empty() || pattern.starts_with('#') {
            continue;
        }
        let glob = GlobPattern::parse(pattern);
        if glob.inverse {
            let dm: Vec<String> = res_dirs
                .iter()
                .filter(|d| glob.matches(d))
                .cloned()
                .collect();
            let fm: Vec<String> = if glob.directory_only || (glob.exact_match && !dm.is_empty()) {
                Vec::new()
            } else {
                res_files
                    .iter()
                    .filter(|f| glob.matches(f))
                    .cloned()
                    .collect()
            };
            for d in dm {
                res_dirs.remove(&d);
            }
            for f in fm {
                res_files.remove(&f);
            }
        } else {
            let dm: Vec<String> = source
                .dirs
                .iter()
                .filter(|d| glob.matches(d))
                .cloned()
                .collect();
            let fm: Vec<String> = if glob.directory_only || (glob.exact_match && !dm.is_empty()) {
                Vec::new()
            } else {
                source
                    .files
                    .iter()
                    .filter(|f| glob.matches(f))
                    .cloned()
                    .collect()
            };
            res_dirs.extend(dm);
            res_files.extend(fm);
        }
    }
}

pub fn load_i18nignore(base: &Path) -> Vec<String> {
    let path = base.join(".i18nignore");
    match fs::read_to_string(path) {
        Ok(text) => text
            .split('\n')
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub fn select_files(
    source: &GlObject,
    pattern: &str,
    only: Option<&str>,
    ignore: &[String],
) -> Vec<String> {
    let mut files = select(&[pattern.to_string()], source);
    if let Some(only_pat) = only {
        let sub = GlObject {
            files,
            dirs: source.dirs.clone(),
        };
        files = select(&[only_pat.to_string()], &sub);
    }
    reject(ignore, &files, &source.dirs)
}
