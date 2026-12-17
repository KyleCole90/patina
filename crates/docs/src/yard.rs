use indexmap::IndexMap;
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YardTag {
    pub tag_name: String,
    /// Raw dedented tag body (as YARD passes to `create_tag(tag_name, tag_buf)`).
    pub raw_text: String,
    /// For `@see` (and other `with_name` tags): first token.
    pub name: Option<String>,
    /// For `@see` or typed tags: remaining text (for raw tags, equals `raw_text`).
    pub text: String,
    /// For typed tags (e.g. `@raise`, or OpenAPI's `with_types`/`with_types_and_name`).
    pub types: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YardAppendix {
    pub path: String,
    pub namespace: String,
    pub name: String,
    pub title: String,
    pub docstring: String,
    pub tags: Vec<YardTag>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YardMethod {
    pub path: String,
    pub name: String,
    pub file: String,
    pub line: usize,
    pub docstring: String,
    pub tags: Vec<YardTag>,
    /// True when the method body contains `raise <Const>` (YARD's ExceptionHandler adds an implicit visible `@raise` tag).
    pub has_implicit_raise: bool,
}

impl YardMethod {
    pub fn tags_named(&self, name: &str) -> Vec<&YardTag> {
        self.tags.iter().filter(|t| t.tag_name == name).collect()
    }

    pub fn tag(&self, name: &str) -> Option<&YardTag> {
        self.tags.iter().find(|t| t.tag_name == name)
    }

    pub fn has_tag(&self, name: &str) -> bool {
        self.tag(name).is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YardClass {
    pub path: String,
    pub name: String,
    pub namespace: String,
    pub file: String,
    /// Line of the first definition in `file`.
    pub line: usize,
    pub docstring: String,
    pub tags: Vec<YardTag>,
    pub methods: Vec<YardMethod>,
    pub appendixes: Vec<YardAppendix>,
}

impl YardClass {
    pub fn tags_named(&self, name: &str) -> Vec<&YardTag> {
        self.tags.iter().filter(|t| t.tag_name == name).collect()
    }

    pub fn tag(&self, name: &str) -> Option<&YardTag> {
        self.tags.iter().find(|t| t.tag_name == name)
    }

    pub fn has_tag(&self, name: &str) -> bool {
        self.tag(name).is_some()
    }
}

#[derive(Clone, Debug)]
pub struct YardRegistry {
    pub classes: Vec<YardClass>,
    pub appendix_by_key: IndexMap<String, YardAppendix>,
}

impl YardRegistry {
    /// Parse the standard `doc:api` file globs from `repo_root`.
    /// Matches YARD's `Dir[p].sort_by { |d| [d.length, d] }` per glob pattern.
    pub fn parse_api_docs(repo_root: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        // Glob 1: app/controllers/**/*.rb
        let mut g1 = Vec::new();
        collect_rb_recursive(&repo_root.join("app/controllers"), repo_root, &mut g1);
        g1.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
        files.extend(g1);

        // Glob 2: {gems,vendor}/plugins/*/app/controllers/**/*.rb
        let mut g2 = Vec::new();
        for base in ["gems/plugins", "vendor/plugins"] {
            let pdir = repo_root.join(base);
            if let Ok(entries) = fs::read_dir(&pdir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        collect_rb_recursive(&p.join("app/controllers"), repo_root, &mut g2);
                    }
                }
            }
        }
        g2.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
        files.extend(g2);

        // Glob 3: {gems,vendor}/plugins/*/lib/*.rb
        let mut g3 = Vec::new();
        for base in ["gems/plugins", "vendor/plugins"] {
            let pdir = repo_root.join(base);
            if let Ok(entries) = fs::read_dir(&pdir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        let lib_dir = p.join("lib");
                        if let Ok(lib_entries) = fs::read_dir(&lib_dir) {
                            for le in lib_entries.flatten() {
                                let lp = le.path();
                                if lp.is_file() && lp.extension().is_some_and(|x| x == "rb") {
                                    if let Ok(rel) = lp.strip_prefix(repo_root) {
                                        g3.push(rel.to_string_lossy().into_owned());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        g3.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
        files.extend(g3);

        Self::parse_files(repo_root, &files)
    }

    /// Parse the `doc:openapi` controller globs (`app/controllers/**/*_controller.rb` +
    /// `gems/plugins/*/app/controllers/**/*_controller.rb`).
    pub fn parse_openapi_controllers(repo_root: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        let mut g1 = Vec::new();
        collect_controller_rb_recursive(&repo_root.join("app/controllers"), repo_root, &mut g1);
        g1.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
        files.extend(g1);

        let mut g2 = Vec::new();
        let pdir = repo_root.join("gems/plugins");
        if let Ok(entries) = fs::read_dir(&pdir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    collect_controller_rb_recursive(
                        &p.join("app/controllers"),
                        repo_root,
                        &mut g2,
                    );
                }
            }
        }
        g2.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
        files.extend(g2);

        Self::parse_files(repo_root, &files)
    }

    pub fn parse_files(repo_root: &Path, rel_files: &[String]) -> Result<Self, String> {
        let mut classes: IndexMap<String, YardClass> = IndexMap::new();
        let mut appendix_by_key: IndexMap<String, YardAppendix> = IndexMap::new();

        for rel in rel_files {
            let full = repo_root.join(rel);
            let src = match fs::read_to_string(&full) {
                Ok(s) => s,
                Err(_) => continue,
            };
            parse_ruby_file(rel, &src, &mut classes, &mut appendix_by_key);
        }

        Ok(YardRegistry {
            classes: classes.into_values().collect(),
            appendix_by_key,
        })
    }

    /// Filter API classes matching `BaseHelper#relevant_object?`.
    pub fn api_classes(&self, show_internal: bool) -> Vec<&YardClass> {
        self.classes
            .iter()
            .filter(|c| c.has_tag("API") && (show_internal || !c.has_tag("internal")))
            .collect()
    }
}

fn collect_rb_recursive(dir: &Path, repo_root: &Path, out: &mut Vec<String>) {
    if !dir.is_dir() {
        return;
    }
    let mut entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => return,
    };
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_rb_recursive(&p, repo_root, out);
        } else if p.extension().is_some_and(|x| x == "rb") {
            if let Ok(rel) = p.strip_prefix(repo_root) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
}

fn collect_controller_rb_recursive(dir: &Path, repo_root: &Path, out: &mut Vec<String>) {
    if !dir.is_dir() {
        return;
    }
    let mut entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => return,
    };
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_controller_rb_recursive(&p, repo_root, out);
        } else if p
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with("_controller.rb"))
        {
            if let Ok(rel) = p.strip_prefix(repo_root) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
}

// ============================================================================
// Comment block extraction + Ruby namespace/class/def scanner
// ============================================================================

#[derive(Clone, Debug)]
struct CommentBlock {
    start_line: usize, // 1-based
    end_line: usize,   // 1-based
    column: usize,
    text: String,
}

fn extract_comment_blocks(src: &str) -> Vec<CommentBlock> {
    let mut blocks: Vec<CommentBlock> = Vec::new();
    let mut seen_code = false;
    let mut in_heredoc: Option<(String, bool)> = None; // (delimiter, allow_indented)
    let mut in_embdoc = false;

    for (idx, raw_line) in src.split('\n').enumerate() {
        let lineno = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if in_embdoc {
            if line.starts_with("=end") {
                in_embdoc = false;
            }
            continue;
        }
        if let Some((ref delim, allow_indent)) = in_heredoc {
            let check = if allow_indent { line.trim_start() } else { line };
            if check.trim_end() == delim {
                in_heredoc = None;
            }
            continue;
        }
        if line.starts_with("=begin") {
            in_embdoc = true;
            continue;
        }

        let trimmed_start = line.trim_start_matches([' ', '\t']);
        let col = line.len() - trimmed_start.len();

        if trimmed_start.starts_with('#') {
            if !seen_code && is_magic_comment(trimmed_start) {
                continue;
            }
            let stripped = strip_yard_comment_prefix(trimmed_start);
            let can_append = blocks.last().is_some_and(|b| {
                b.end_line + 1 == lineno && b.column == col
            });
            if can_append {
                let last = blocks.last_mut().unwrap();
                last.end_line = lineno;
                last.text.push('\n');
                last.text.push_str(stripped);
            } else {
                blocks.push(CommentBlock {
                    start_line: lineno,
                    end_line: lineno,
                    column: col,
                    text: stripped.to_string(),
                });
            }
        } else if !trimmed_start.is_empty() {
            seen_code = true;
            if let Some(hd) = detect_heredoc_opener(line) {
                in_heredoc = Some(hd);
            }
        }
    }
    blocks
}

fn is_magic_comment(trimmed: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)^(#!|#\s*(frozen_string_literal|coding|encoding|warn_indent|shareable_constant_value)\s*:|#\s*-\*-\s*(encoding|coding))").unwrap()
    });
    re.is_match(trimmed)
}

/// Mirrors YARD's `comment.gsub(/^(\#+)\s{0,1}/, '').chomp`.
fn strip_yard_comment_prefix(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b'#' {
        i += 1;
    }
    if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    &s[i..]
}

fn detect_heredoc_opener(line: &str) -> Option<(String, bool)> {
    // Strip trailing comment outside strings/quotes approximately, look for `<<~WORD`, `<<-WORD`, `<<'WORD'`, `<<"WORD"`
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"<<([-~])?['"]?([A-Z][A-Z0-9_]{1,})['"]?"#).unwrap()
    });
    // Avoid matching inside string literals or comments
    let code_part = strip_inline_comment(line);
    if let Some(cap) = re.captures(code_part) {
        let allow_indent = cap.get(1).is_some();
        let delim = cap.get(2)?.as_str().to_string();
        return Some((delim, allow_indent));
    }
    None
}

fn strip_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_sq = false;
    let mut in_dq = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && (in_sq || in_dq) && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
        } else if b == b'"' && !in_sq {
            in_dq = !in_dq;
        } else if b == b'#' && !in_sq && !in_dq {
            return &line[..i];
        }
        i += 1;
    }
    line
}

#[derive(Clone, Debug)]
enum ScopeKind {
    Module(String),
    Class(String),
    Other,
}

fn parse_ruby_file(
    rel_file: &str,
    src: &str,
    classes: &mut IndexMap<String, YardClass>,
    appendix_by_key: &mut IndexMap<String, YardAppendix>,
) {
    let blocks = extract_comment_blocks(src);
    // Map end_line -> block index for quick lookup (YARD checks lineno-1, lineno-2)
    let mut block_by_end: IndexMap<usize, usize> = IndexMap::new();
    for (idx, b) in blocks.iter().enumerate() {
        block_by_end.insert(b.end_line, idx);
    }
    let mut consumed_blocks = vec![false; blocks.len()];

    static RE_MODULE: OnceLock<Regex> = OnceLock::new();
    static RE_CLASS: OnceLock<Regex> = OnceLock::new();
    static RE_DEF: OnceLock<Regex> = OnceLock::new();
    let re_module = RE_MODULE
        .get_or_init(|| Regex::new(r"^module\s+((?:::)?[A-Z][A-Za-z0-9_]*(?:::[A-Z][A-Za-z0-9_]*)*)\b").unwrap());
    let re_class = RE_CLASS
        .get_or_init(|| Regex::new(r"^class\s+((?:::)?[A-Z][A-Za-z0-9_]*(?:::[A-Z][A-Za-z0-9_]*)*)(?:\s*<|\s*;|\s*#|\s*$)").unwrap());
    let re_def = RE_DEF
        .get_or_init(|| Regex::new(r"^def\s+(?:self\.)?([a-zA-Z_][a-zA-Z0-9_]*[?!]?)(?:\s*\(|\s*;|\s*#|\s*$)").unwrap());

    static RE_STRUCT: OnceLock<Regex> = OnceLock::new();
    let re_struct = RE_STRUCT
        .get_or_init(|| Regex::new(r"^([A-Z][A-Za-z0-9_]*)\s*=\s*(?:Struct\.new|Data\.define)\b").unwrap());

    let mut stack: Vec<(usize, ScopeKind)> = Vec::new(); // (indent_col, kind)
    let mut in_heredoc: Option<(String, bool)> = None;
    let mut in_embdoc = false;

    // Also track standalone directive comment blocks (`@!appendix`) inside classes.
    // We record (class_path, block_idx) as we walk lines.
    let mut block_class_context: Vec<Option<String>> = vec![None; blocks.len()];
    let mut block_by_start: IndexMap<usize, usize> = IndexMap::new();
    for (idx, b) in blocks.iter().enumerate() {
        block_by_start.insert(b.start_line, idx);
    }

    let lines: Vec<&str> = src.split('\n').collect();
    for (idx, raw_line) in lines.iter().enumerate() {
        let lineno = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if in_embdoc {
            if line.starts_with("=end") {
                in_embdoc = false;
            }
            continue;
        }
        if let Some((ref delim, allow_indent)) = in_heredoc {
            let check = if allow_indent { line.trim_start() } else { line };
            if check.trim_end() == delim {
                in_heredoc = None;
            }
            continue;
        }
        if line.starts_with("=begin") {
            in_embdoc = true;
            continue;
        }

        let trimmed = line.trim_start_matches([' ', '\t']);
        let col = line.len() - trimmed.len();

        if let Some(&bidx) = block_by_start.get(&lineno) {
            block_class_context[bidx] = current_class_path(&stack);
        }

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Check `end` at matching indentation for module/class scopes
        if trimmed == "end"
            || trimmed.starts_with("end ")
            || trimmed.starts_with("end#")
            || trimmed.starts_with("end;")
        {
            while let Some(&(scol, _)) = stack.last() {
                if scol >= col {
                    stack.pop();
                    if scol == col {
                        break;
                    }
                } else {
                    break;
                }
            }
            continue;
        }

        let is_single_line_def = trimmed.contains("; end") || trimmed.ends_with(" end");

        if let Some(cap) = re_module.captures(trimmed) {
            let raw_name = cap.get(1).unwrap().as_str();
            let full_path = resolve_const_path(&stack, raw_name);
            // A comment right above a module documents the module, not what follows.
            if let Some(bidx) = find_attached_comment(lineno, &block_by_end, &consumed_blocks) {
                consumed_blocks[bidx] = true;
            }
            if !is_single_line_def {
                stack.push((col, ScopeKind::Module(full_path)));
            }
            if let Some(hd) = detect_heredoc_opener(line) {
                in_heredoc = Some(hd);
            }
            continue;
        }

        if let Some(cap) = re_class.captures(trimmed) {
            let raw_name = cap.get(1).unwrap().as_str();
            let full_path = resolve_const_path(&stack, raw_name);
            let (ns, short_name) = split_const_path(&full_path);

            let comment_idx = find_attached_comment(lineno, &block_by_end, &consumed_blocks);
            if let Some(bidx) = comment_idx {
                consumed_blocks[bidx] = true;
                let parsed = parse_docstring(&blocks[bidx].text);
                let entry = classes.entry(full_path.clone()).or_insert_with(|| YardClass {
                    path: full_path.clone(),
                    name: short_name.clone(),
                    namespace: ns.clone(),
                    file: rel_file.to_string(),
                    line: lineno,
                    docstring: String::new(),
                    tags: Vec::new(),
                    methods: Vec::new(),
                    appendixes: Vec::new(),
                });
                if !parsed.text.is_empty() || !parsed.tags.is_empty() {
                    if entry.docstring.is_empty() && entry.tags.is_empty() {
                        entry.docstring = parsed.text;
                        entry.tags = parsed.tags;
                        entry.file = rel_file.to_string();
                    } else if parsed.tags.iter().any(|t| t.tag_name == "API") {
                        entry.docstring = parsed.text;
                        entry.tags = parsed.tags;
                        entry.file = rel_file.to_string();
                    }
                }
                for app in parsed.appendixes {
                    let a = make_appendix(&full_path, app.0, app.1);
                    appendix_by_key.insert(a.path.clone(), a.clone());
                    entry.appendixes.push(a);
                }
            } else {
                classes.entry(full_path.clone()).or_insert_with(|| YardClass {
                    path: full_path.clone(),
                    name: short_name,
                    namespace: ns,
                    file: rel_file.to_string(),
                    line: lineno,
                    docstring: String::new(),
                    tags: Vec::new(),
                    methods: Vec::new(),
                    appendixes: Vec::new(),
                });
            }

            if !is_single_line_def {
                stack.push((col, ScopeKind::Class(full_path)));
            }
            if let Some(hd) = detect_heredoc_opener(line) {
                in_heredoc = Some(hd);
            }
            continue;
        }

        // YARD's ConstantHandler makes `Const = Struct.new(...)` / `Data.define(...)`
        // a class in the enclosing namespace.
        if let Some(cap) = re_struct.captures(trimmed) {
            if matches!(stack.last(), Some((_, ScopeKind::Class(_) | ScopeKind::Module(_)))) {
                let full_path = resolve_const_path(&stack, cap.get(1).unwrap().as_str());
                let (ns, short_name) = split_const_path(&full_path);
                let docstring = match find_attached_comment(lineno, &block_by_end, &consumed_blocks) {
                    Some(bidx) => {
                        consumed_blocks[bidx] = true;
                        parse_docstring(&blocks[bidx].text).text
                    }
                    None => String::new(),
                };
                classes.entry(full_path.clone()).or_insert_with(|| YardClass {
                    path: full_path,
                    name: short_name,
                    namespace: ns,
                    file: rel_file.to_string(),
                    line: lineno,
                    docstring,
                    tags: Vec::new(),
                    methods: Vec::new(),
                    appendixes: Vec::new(),
                });
            }
        }

        // Only consider instance methods directly inside a class (not `def self.foo` unless needed — wait, check if any API methods are `def self.`)
        if let Some(cap) = re_def.captures(trimmed) {
            if !trimmed.starts_with("def self.") {
                if let Some(cls_path) = current_class_path(&stack) {
                    let meth_name = cap.get(1).unwrap().as_str().to_string();
                    let comment_idx = find_attached_comment(lineno, &block_by_end, &consumed_blocks);
                    let (docstring, tags, apps) = if let Some(bidx) = comment_idx {
                        consumed_blocks[bidx] = true;
                        let parsed = parse_docstring(&blocks[bidx].text);
                        (parsed.text, parsed.tags, parsed.appendixes)
                    } else {
                        (String::new(), Vec::new(), Vec::new())
                    };
                    if let Some(cls) = classes.get_mut(&cls_path) {
                        for (aname, abody) in apps {
                            let a = make_appendix(&cls_path, aname, abody);
                            appendix_by_key.insert(a.path.clone(), a.clone());
                            cls.appendixes.push(a);
                        }
                        let has_implicit_raise = if docstring.is_empty() && !is_single_line_def {
                            method_body_has_const_raise(&lines, idx + 1, col)
                        } else {
                            false
                        };
                        let mpath = format!("{cls_path}#{meth_name}");
                        if let Some(existing) = cls.methods.iter_mut().find(|m| m.name == meth_name) {
                            if !docstring.is_empty() || !tags.is_empty() {
                                existing.docstring = docstring;
                                existing.tags = tags;
                                existing.file = rel_file.to_string();
                                existing.line = lineno;
                                existing.has_implicit_raise = has_implicit_raise;
                            }
                        } else {
                            cls.methods.push(YardMethod {
                                path: mpath,
                                name: meth_name,
                                file: rel_file.to_string(),
                                line: lineno,
                                docstring,
                                tags,
                                has_implicit_raise,
                            });
                        }
                    }
                }
            }
            if !is_single_line_def && !trimmed.contains(" = ") {
                stack.push((col, ScopeKind::Other));
            }
            if let Some(hd) = detect_heredoc_opener(line) {
                in_heredoc = Some(hd);
            }
            continue;
        }

        // Track `class << self` so methods inside it aren't mistaken for instance methods
        if trimmed.starts_with("class <<") && !is_single_line_def {
            stack.push((col, ScopeKind::Other));
        }

        if let Some(hd) = detect_heredoc_opener(line) {
            in_heredoc = Some(hd);
        }
    }

    // Process unconsumed comment blocks for `@!appendix` directives
    for (bidx, block) in blocks.iter().enumerate() {
        if consumed_blocks[bidx] {
            continue;
        }
        if !block.text.contains("@!appendix") {
            continue;
        }
        if let Some(cls_path) = &block_class_context[bidx] {
            let parsed = parse_docstring(&block.text);
            for (aname, abody) in parsed.appendixes {
                let app = make_appendix(cls_path, aname, abody);
                appendix_by_key.insert(app.path.clone(), app.clone());
                if let Some(cls) = classes.get_mut(cls_path) {
                    cls.appendixes.push(app);
                }
            }
        }
    }
}

fn method_body_has_const_raise(lines: &[&str], start_idx: usize, def_col: usize) -> bool {
    static RAISE_RE: OnceLock<Regex> = OnceLock::new();
    let re = RAISE_RE.get_or_init(|| Regex::new(r"\braise\s+(?:::)?[A-Z][A-Za-z0-9_:]*").unwrap());
    for raw in &lines[start_idx..] {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let col = line.len() - trimmed.len();
        if col <= def_col
            && (trimmed == "end"
                || trimmed.starts_with("end ")
                || trimmed.starts_with("end#")
                || trimmed.starts_with("end;"))
        {
            break;
        }
        if col == def_col + 2 && re.is_match(trimmed) {
            return true;
        }
    }
    false
}

fn find_attached_comment(
    lineno: usize,
    block_by_end: &IndexMap<usize, usize>,
    consumed: &[bool],
) -> Option<usize> {
    if lineno > 1 {
        if let Some(&bidx) = block_by_end.get(&(lineno - 1)) {
            if !consumed[bidx] {
                return Some(bidx);
            }
        }
    }
    if lineno > 2 {
        if let Some(&bidx) = block_by_end.get(&(lineno - 2)) {
            if !consumed[bidx] {
                return Some(bidx);
            }
        }
    }
    None
}

fn current_class_path(stack: &[(usize, ScopeKind)]) -> Option<String> {
    for (_, kind) in stack.iter().rev() {
        match kind {
            ScopeKind::Class(p) => return Some(p.clone()),
            ScopeKind::Module(_) => return None,
            ScopeKind::Other => {}
        }
    }
    None
}

fn resolve_const_path(stack: &[(usize, ScopeKind)], raw_name: &str) -> String {
    if let Some(stripped) = raw_name.strip_prefix("::") {
        return stripped.to_string();
    }
    for (_, kind) in stack.iter().rev() {
        match kind {
            ScopeKind::Module(p) | ScopeKind::Class(p) => {
                return format!("{p}::{raw_name}");
            }
            ScopeKind::Other => {}
        }
    }
    raw_name.to_string()
}

fn split_const_path(full: &str) -> (String, String) {
    match full.rsplit_once("::") {
        Some((ns, name)) => (ns.to_string(), name.to_string()),
        None => (String::new(), full.to_string()),
    }
}

// ============================================================================
// YARD DocstringParser (mirrors yard/docstring_parser.rb)
// ============================================================================

#[derive(Clone, Debug)]
pub struct ParsedDocstring {
    pub text: String,
    pub tags: Vec<YardTag>,
    pub appendixes: Vec<(String, String)>, // (title, body)
}

pub fn parse_docstring(content: &str) -> ParsedDocstring {
    if content.is_empty() {
        return ParsedDocstring {
            text: String::new(),
            tags: Vec::new(),
            appendixes: Vec::new(),
        };
    }

    static META_MATCH: OnceLock<Regex> = OnceLock::new();
    let meta_re = META_MATCH
        .get_or_init(|| Regex::new(r"(?i)^@(!)?((?:\w\.?)+)(?:\s+(.*))?$").unwrap());

    let lines: Vec<&str> = content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut docstring = String::new();
    let mut tags = Vec::new();
    let mut appendixes = Vec::new();

    let mut last_indent = 0usize;
    let mut orig_indent = 0usize;
    let mut is_directive = false;
    let mut last_line = "";
    let mut tag_name: Option<String> = None;
    let mut tag_buf: Vec<String> = Vec::new();

    for idx in 0..=lines.len() {
        let done = idx == lines.len();
        let line = if done { "" } else { lines[idx] };
        let indent = leading_ws_len(line);
        let empty = line.trim().is_empty();

        if let Some(ref tname) = tag_name {
            let starts_new_tag = indent <= last_indent && meta_re.is_match(line);
            let ended = (indent < orig_indent && !empty)
                || done
                || (indent == 0 && !empty)
                || starts_new_tag;
            if ended {
                let buf = tag_buf.join("\n");
                if is_directive && tname == "appendix" {
                    let (title, body) = match buf.split_once('\n') {
                        Some((t, b)) => (t.trim().to_string(), b.trim().to_string()),
                        None => (buf.trim().to_string(), String::new()),
                    };
                    if !title.is_empty() {
                        appendixes.push((title, body));
                    }
                } else if !is_directive && !is_known_directive(tname) {
                    if let Some(tag) = create_tag(tname, &buf) {
                        tags.push(tag);
                    }
                }
                tag_name = None;
                tag_buf.clear();
                is_directive = false;
                orig_indent = 0;
            }
        }

        if !done {
            if let Some(cap) = meta_re.captures(line) {
                is_directive = cap.get(1).is_some();
                tag_name = Some(cap.get(2).unwrap().as_str().to_string());
                tag_buf = vec![cap.get(3).map_or("", |m| m.as_str()).to_string()];
            } else if tag_name.is_some() && indent >= orig_indent && !empty {
                if orig_indent == 0 {
                    orig_indent = indent;
                }
                let last_empty = last_line.trim().is_empty();
                if last_empty {
                    tag_buf.push(String::new());
                }
                tag_buf.push(strip_indent_chars(line, orig_indent).to_string());
            } else if tag_name.is_none() {
                docstring.push_str(line);
                docstring.push('\n');
            }
        }

        last_indent = indent;
        last_line = line;
    }

    tags.sort_by(|a, b| a.tag_name.cmp(&b.tag_name));
    ParsedDocstring {
        text: docstring.trim().to_string(),
        tags,
        appendixes,
    }
}

fn make_appendix(cls_path: &str, name: String, body: String) -> YardAppendix {
    let parsed = parse_docstring(&body);
    let path = format!(".appendix.{cls_path}.{name}");
    YardAppendix {
        path,
        namespace: cls_path.to_string(),
        title: format!("Appendix: {name}"),
        name,
        docstring: parsed.text,
        tags: parsed.tags,
    }
}

fn leading_ws_len(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

fn strip_indent_chars(line: &str, count: usize) -> &str {
    let mut n = 0;
    for (i, b) in line.bytes().enumerate() {
        if n == count {
            return &line[i..];
        }
        if b == b' ' || b == b'\t' {
            n += 1;
        } else {
            return &line[i..];
        }
    }
    ""
}

fn is_known_directive(name: &str) -> bool {
    matches!(
        name,
        "attribute" | "endgroup" | "group" | "macro" | "method" | "parse" | "scope" | "visibility" | "appendix"
    )
}

fn is_known_api_tag(name: &str) -> bool {
    matches!(
        name,
        "API"
            | "argument"
            | "deprecated_argument"
            | "deprecated_method"
            | "request_field"
            | "response_field"
            | "deprecated_response_field"
            | "example_request"
            | "example_response"
            | "subtopic"
            | "beta"
            | "object"
            | "returns"
            | "internal"
            | "hint"
            | "model"
            | "include"
            | "see"
            | "note"
            | "param"
            | "return"
            | "raise"
            | "example"
            | "deprecated"
            | "todo"
            | "author"
            | "since"
            | "version"
            | "yield"
            | "yieldparam"
            | "yieldreturn"
            | "option"
            | "overload"
            | "abstract"
            | "api"
            | "private"
    )
}

fn create_tag(tag_name: &str, raw_buf: &str) -> Option<YardTag> {
    if !is_known_api_tag(tag_name) {
        return None;
    }
    match tag_name {
        "see" => {
            // `with_name`: first whitespace-delimited token is `name`, rest is `text`
            let trimmed = raw_buf.trim();
            let (name, text) = match trimmed.split_once(char::is_whitespace) {
                Some((n, rest)) => (n.to_string(), rest.trim().to_string()),
                None => (trimmed.to_string(), String::new()),
            };
            Some(YardTag {
                tag_name: tag_name.to_string(),
                raw_text: raw_buf.to_string(),
                name: Some(name),
                text,
                types: None,
            })
        }
        "raise" => {
            let (types, text) = parse_tag_with_types(raw_buf);
            Some(YardTag {
                tag_name: tag_name.to_string(),
                raw_text: raw_buf.to_string(),
                name: None,
                text,
                types,
            })
        }
        "param" => {
            let (types, name, text) = parse_tag_with_types_and_name(raw_buf);
            Some(YardTag {
                tag_name: tag_name.to_string(),
                raw_text: raw_buf.to_string(),
                name,
                text,
                types,
            })
        }
        _ => Some(YardTag {
            tag_name: tag_name.to_string(),
            raw_text: raw_buf.to_string(),
            name: None,
            text: raw_buf.trim().to_string(),
            types: None,
        }),
    }
}

/// Mirrors `YARD::Tags::DefaultFactory#parse_tag_with_types(tag_name, text)`.
pub fn parse_tag_with_types(raw: &str) -> (Option<Vec<String>>, String) {
    let trimmed = raw.trim_start();
    if let Some((types, rest)) = extract_types_and_name_from_front(trimmed) {
        (Some(types), rest.trim().to_string())
    } else {
        (None, raw.trim().to_string())
    }
}

/// Mirrors `YARD::Tags::DefaultFactory#parse_tag_with_types_and_name(tag_name, text)`.
/// Used by `doc:openapi` (`CanvasAdapter`) for `@argument` and `@model`.
pub fn parse_tag_with_types_and_name(raw: &str) -> (Option<Vec<String>>, Option<String>, String) {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() {
        return (None, None, String::new());
    }
    // Case 1: starts with `[Types] name text`
    if trimmed.starts_with('[') {
        if let Some((types, rest)) = extract_types_and_name_from_front(trimmed) {
            let rest = rest.trim_start();
            let (name, text) = split_first_word(rest);
            return (Some(types), name, text);
        }
    }
    // Case 2: `name [Types] text` or `name[nested] [Types] text` (YARD matches `^([^\s\[<]+)` then optional `[Types]`)
    let bytes = trimmed.as_bytes();
    let mut name_end = 0;
    while name_end < bytes.len()
        && !bytes[name_end].is_ascii_whitespace()
        && bytes[name_end] != b'['
    {
        name_end += 1;
    }
    if name_end == 0 {
        return (None, None, trimmed.to_string());
    }
    let name = trimmed[..name_end].to_string();
    let after_name = trimmed[name_end..].trim_start();
    if after_name.starts_with('[') {
        if let Some((types, rest)) = extract_types_and_name_from_front(after_name) {
            let types_opt = if types.is_empty() { None } else { Some(types) };
            return (types_opt, Some(name), rest.trim().to_string());
        }
    }
    (None, Some(name), after_name.to_string())
}

fn split_first_word(s: &str) -> (Option<String>, String) {
    if s.is_empty() {
        return (None, String::new());
    }
    match s.find(char::is_whitespace) {
        Some(idx) => (Some(s[..idx].to_string()), s[idx..].trim_start().to_string()),
        None => (Some(s.to_string()), String::new()),
    }
}

fn extract_types_and_name_from_front(s: &str) -> Option<(Vec<String>, &str)> {
    if !s.starts_with('[') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut end = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'[' | b'<' | b'{' | b'(' => depth += 1,
            b']' | b'>' | b'}' | b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && b == b']' {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    let inner = &s[1..end];
    let rest = &s[end + 1..];
    // Split top-level commas
    let mut types = Vec::new();
    let mut cur = String::new();
    let mut d = 0usize;
    for ch in inner.chars() {
        match ch {
            '[' | '<' | '{' | '(' => {
                d += 1;
                cur.push(ch);
            }
            ']' | '>' | '}' | ')' => {
                d = d.saturating_sub(1);
                cur.push(ch);
            }
            ',' if d == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() {
                    types.push(t);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let t = cur.trim().to_string();
    if !t.is_empty() {
        types.push(t);
    }
    Some((types, rest))
}

#[allow(dead_code)]
fn parse_appendix_block(cls_path: &str, block_text: &str) -> Option<YardAppendix> {
    let mut lines = block_text.lines();
    let first = lines.next()?;
    let rest_title = first.trim().strip_prefix("@!appendix")?.trim();
    if rest_title.is_empty() {
        return None;
    }
    let body_lines: Vec<&str> = lines.collect();
    // Dedent body lines by minimum non-empty leading indent (matching YARD directive body dedent)
    let min_indent = body_lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| leading_ws_len(l))
        .min()
        .unwrap_or(0);
    let dedented: String = body_lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                ""
            } else {
                strip_indent_chars(l, min_indent)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let parsed = parse_docstring(&dedented);
    let name = rest_title.to_string();
    let path = format!(".appendix.{cls_path}.{name}");
    Some(YardAppendix {
        path,
        namespace: cls_path.to_string(),
        title: format!("Appendix: {name}"),
        name,
        docstring: parsed.text,
        tags: parsed.tags,
    })
}

/// Load `Schemas::Docs::*` Ruby schema files (e.g. `lib/schemas/docs/user.rb`) into JSON strings.
pub fn load_lib_doc_schemas(repo_root: &Path) -> IndexMap<String, serde_json::Value> {
    let mut out = IndexMap::new();
    let dir = repo_root.join("lib/schemas/docs");
    if !dir.is_dir() {
        return out;
    }
    let mut files = Vec::new();
    collect_rb_recursive(&dir, repo_root, &mut files);
    for rel in files {
        let full = repo_root.join(&rel);
        let Ok(src) = fs::read_to_string(&full) else {
            continue;
        };
        if let Some(val) = parse_ruby_schema_hash(&src) {
            let class_name = rel
                .strip_prefix("lib/schemas/docs/")
                .unwrap_or(&rel)
                .trim_end_matches(".rb")
                .split('/')
                .map(crate::util::camelize)
                .collect::<Vec<_>>()
                .join("::");
            let key = val
                .get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(class_name);
            out.insert(key, val);
        }
    }
    out
}

/// Parse `def self.schema { ... } end` Ruby literal hash from `lib/schemas/docs/*.rb`.
fn parse_ruby_schema_hash(src: &str) -> Option<serde_json::Value> {
    let idx = src.find("def self.schema")?;
    let after = &src[idx..];
    let brace = after.find('{')?;
    let mut p = RubyLiteralParser::new(&after[brace..]);
    p.parse_value()
}

struct RubyLiteralParser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> RubyLiteralParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, pos: 0 }
    }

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

    fn parse_value(&mut self) -> Option<serde_json::Value> {
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_hash(),
            b'[' => self.parse_array(),
            b'"' | b'\'' => self.parse_string().map(serde_json::Value::String),
            b':' => {
                self.pos += 1;
                let ident = self.parse_ident()?;
                Some(serde_json::Value::String(ident))
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => {
                let ident = self.parse_ident()?;
                match ident.as_str() {
                    "true" => Some(serde_json::Value::Bool(true)),
                    "false" => Some(serde_json::Value::Bool(false)),
                    "nil" => Some(serde_json::Value::Null),
                    _ => Some(serde_json::Value::String(ident)),
                }
            }
        }
    }

    fn parse_hash(&mut self) -> Option<serde_json::Value> {
        self.pos += 1; // '{'
        let mut map = serde_json::Map::new();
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
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Some(serde_json::Value::Object(map))
    }

    fn parse_array(&mut self) -> Option<serde_json::Value> {
        self.pos += 1; // '['
        let mut arr = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            arr.push(self.parse_value()?);
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Some(serde_json::Value::Array(arr))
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
                self.pos += 2;
            } else if b == q {
                self.pos += 1;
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

    fn parse_number(&mut self) -> Option<serde_json::Value> {
        let start = self.pos;
        let bytes = self.s.as_bytes();
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b'0'..=b'9' => self.pos += 1,
                b'.' => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let s = &self.s[start..self.pos];
        if is_float {
            let f: f64 = s.parse().ok()?;
            serde_json::Number::from_f64(f).map(serde_json::Value::Number)
        } else {
            let n: i64 = s.parse().ok()?;
            Some(serde_json::Value::Number(n.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yard_matches_ruby_reference() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let reg = YardRegistry::parse_api_docs(&repo).unwrap();

        let schemas = load_lib_doc_schemas(&repo);
        assert!(schemas.contains_key("User"), "expected User schema from lib/schemas/docs/user.rb");

        let ref_path = Path::new("/scratch/wave29/tool-docs/ref/yard_api.json");
        if !ref_path.exists() {
            return;
        }
        let ref_classes: Vec<serde_json::Value> =
            serde_json::from_str(&fs::read_to_string(ref_path).unwrap()).unwrap();
        let got_classes: Vec<&YardClass> = reg.api_classes(true);

        let ref_map: IndexMap<String, &serde_json::Value> = ref_classes
            .iter()
            .map(|c| (c["path"].as_str().unwrap().to_string(), c))
            .collect();
        let got_map: IndexMap<String, &YardClass> = got_classes
            .iter()
            .map(|c| (c.path.clone(), *c))
            .collect();

        let ref_only: Vec<_> = ref_map.keys().filter(|k| !got_map.contains_key(*k)).collect();
        let got_only: Vec<_> = got_map.keys().filter(|k| !ref_map.contains_key(*k)).collect();
        assert!(
            ref_only.is_empty() && got_only.is_empty(),
            "Class set mismatch! ref={} got={} ref_only={:?} got_only={:?}",
            ref_map.len(),
            got_map.len(),
            ref_only,
            got_only
        );

        let mut diffs = Vec::new();
        for (path, rc) in &ref_map {
            let gc = got_map[path];
            if rc["docstring"].as_str().unwrap() != gc.docstring {
                diffs.push(format!("class docstring diff on {path}"));
            }
            let r_apps = rc["appendixes"].as_array().unwrap();
            if r_apps.len() != gc.appendixes.len() {
                diffs.push(format!(
                    "appendix count diff on {path}: ref={} got={}",
                    r_apps.len(),
                    gc.appendixes.len()
                ));
            } else {
                for (ra, ga) in r_apps.iter().zip(gc.appendixes.iter()) {
                    if ra["name"].as_str().unwrap() != ga.name
                        || ra["docstring"].as_str().unwrap() != ga.docstring
                    {
                        diffs.push(format!("appendix content diff on {path}: {}", ga.name));
                    }
                }
            }
            let r_meths = rc["methods"].as_array().unwrap();
            let g_meths: Vec<&YardMethod> =
                gc.methods.iter().filter(|m| m.has_tag("API")).collect();
            let r_mnames: Vec<&str> = r_meths
                .iter()
                .map(|m| m["name"].as_str().unwrap())
                .collect();
            let g_mnames: Vec<&str> = g_meths.iter().map(|m| m.name.as_str()).collect();
            if r_mnames != g_mnames {
                diffs.push(format!(
                    "methods mismatch on {path}: ref={r_mnames:?} got={g_mnames:?}"
                ));
                continue;
            }
            for (rm, gm) in r_meths.iter().zip(g_meths.iter()) {
                if rm["docstring"].as_str().unwrap() != gm.docstring {
                    diffs.push(format!(
                        "method docstring diff on {}#{}: ref={:?} got={:?}",
                        path,
                        gm.name,
                        &rm["docstring"].as_str().unwrap()[..rm["docstring"].as_str().unwrap().len().min(80)],
                        &gm.docstring[..gm.docstring.len().min(80)]
                    ));
                }
                let r_tags = rm["tags"].as_array().unwrap();
                let r_tlist: Vec<(&str, &str)> = r_tags
                    .iter()
                    .map(|t| (t["tag_name"].as_str().unwrap(), t["text"].as_str().unwrap()))
                    .filter(|(n, _)| *n != "raise")
                    .collect();
                let g_tlist: Vec<(&str, &str)> = gm
                    .tags
                    .iter()
                    .map(|t| (t.tag_name.as_str(), t.text.as_str()))
                    .filter(|(n, _)| *n != "raise")
                    .collect();
                if r_tlist != g_tlist {
                    diffs.push(format!(
                        "method tags diff on {}#{}: ref_len={} got_len={} first_diff={:?}",
                        path,
                        gm.name,
                        r_tlist.len(),
                        g_tlist.len(),
                        r_tlist
                            .iter()
                            .zip(g_tlist.iter())
                            .find(|(a, b)| a != b)
                    ));
                }
            }
        }
        assert!(
            diffs.is_empty(),
            "YARD parse diffs ({}):\n{}",
            diffs.len(),
            diffs[..diffs.len().min(20)].join("\n")
        );
    }
}
