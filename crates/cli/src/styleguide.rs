//! `rake css:styleguide`: `bin/dress_code config/styleguide.yml` from the
//! dress_code 1.2.1 gem. It extracts `@styleguide` comment blocks from the
//! stylesheets, renders each with Redcarpet (code blocks through Pygments)
//! and writes them through a Mustache template into `out_file`.

mod mustache;
mod pygments;

use crate::Result;
use mustache::Value;
use std::{fs, path::Path};
use yaml_rust2::{Yaml, YamlLoader};

const STATIC_TEMPLATE: &str = include_str!("styleguide/static/styleguide.html.mustache");
const BASE_CSS: &str = include_str!("styleguide/static/base.css");
const GITHUB_CSS: &str = include_str!("styleguide/static/github.css");
const DOCS_JS: &str = include_str!("styleguide/static/docs.js");

struct Doc {
    component: String,
    prose: String,
    relative_path: String,
}

pub fn run() -> Result<()> {
    println!("--> creating styleguide");
    generate(Path::new("config/styleguide.yml")).map_err(|e| format!("error running dress_code: {e}").into())
}

fn generate(config_path: &Path) -> Result<()> {
    let config = fs::read_to_string(config_path)
        .map_err(|_| format!("Could not find config file at '{}'.", config_path.display()))?;
    let config = YamlLoader::load_from_str(&config)?.into_iter().next().unwrap_or(Yaml::Null);
    let string = |key: &str| config[key].as_str().map(str::to_string);
    // `nil` defaults to true; otherwise Ruby truthiness.
    let flag = |key: &str| !matches!(config[key], Yaml::Boolean(false)) ;
    let out_file = string("out_file").ok_or("I need an `out_file` in your config")?;
    let glob = string("glob").ok_or("I need a `glob` in your config")?;
    let base_dir = string("base_dir");

    let mut docs = vec![];
    for path in glob_files(&glob)? {
        let src = fs::read_to_string(&path)?;
        let src = src.strip_prefix('\u{feff}').unwrap_or(&src);
        let relative = match &base_dir {
            Some(base) if !base.is_empty() => path.replace(base.as_str(), ""),
            _ => path.clone(),
        };
        let relative = relative.strip_prefix('/').unwrap_or(&relative).to_string();
        for m in extractor().captures_iter(src) {
            docs.push(Doc {
                component: m[1].to_string(),
                prose: m[2].trim_matches(|c| matches!(c, '\0' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ')).to_string(),
                relative_path: relative.clone(),
            });
        }
    }
    docs.sort_by(|a, b| a.component.cmp(&b.component));

    let mut items = vec![];
    for doc in &docs {
        let mut failure = None;
        let prose = redcarpet::render_html_with_block_code(
            &doc.prose,
            redcarpet::EXT_FENCED_CODE | redcarpet::EXT_STRIKETHROUGH | redcarpet::EXT_SUPERSCRIPT,
            0,
            &mut |code, lang| match block_code(code, lang) {
                Ok(html) => html,
                Err(e) => {
                    failure.get_or_insert(e);
                    String::new()
                }
            },
        );
        if let Some(e) = failure {
            return Err(format!("{} ({}): {e}", doc.component, doc.relative_path).into());
        }
        items.push(mustache::Context::from([
            ("id", Value::Str(doc.component.replace(' ', "_").to_lowercase())),
            ("prose", Value::Str(prose)),
            ("component", Value::Str(doc.component.clone())),
            ("file", Value::Str(doc.relative_path.clone())),
        ]));
    }

    let template = match string("template") {
        Some(path) => {
            let t = fs::read_to_string(&path)?;
            t.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(t)
        }
        None => STATIC_TEMPLATE.to_string(),
    };
    let optional = |on: bool, s: String| if on { Value::Str(s) } else { Value::Nil };
    let data = mustache::Context::from([
        ("docs", Value::List(items)),
        ("css", list_value(&config["css"])),
        ("js", list_value(&config["js"])),
        ("dress_code_css", optional(flag("dress_code_css"), format!("{BASE_CSS}{GITHUB_CSS}"))),
        ("dress_code_js", optional(flag("dress_code_js"), DOCS_JS.to_string())),
    ]);
    let html = mustache::render(&template, &data)?;
    println!("# writing file: {out_file}");
    fs::write(&out_file, html)?;
    Ok(())
}

/// `css:`/`js:` config lists: each entry is a plain string in the template.
fn list_value(y: &Yaml) -> Value {
    match y.as_vec() {
        Some(v) => Value::List(
            v.iter()
                .map(|s| mustache::Context::from([(".", Value::Str(s.as_str().unwrap_or_default().to_string()))]))
                .collect(),
        ),
        None => Value::Nil,
    }
}

/// `DressCode::Renderer#block_code`.
fn block_code(code: &str, lang: Option<&str>) -> std::result::Result<String, String> {
    let syntax = match lang {
        Some("html") => pygments::highlight_html(code).map_err(|e| e.to_string())?,
        // pygments.rb returns empty code unchanged before picking a lexer.
        _ if code.is_empty() => String::new(),
        other => return Err(format!("the Pygments lexer for {other:?} is not ported")),
    };
    Ok(if lang == Some("html") { format!("<div class='code-rendered'>{code}</div> {syntax}") } else { syntax })
}

/// `%r{/*\s+@styleguide\s+([^\n]+)(.+?)\*/}m` (Ruby's `\s` is ASCII).
fn extractor() -> regex::Regex {
    regex::Regex::new(r"(?s)/*[\t\n\x0B\x0C\r ]+@styleguide[\t\n\x0B\x0C\r ]+([^\n]+)(.+?)\*/").unwrap()
}

/// `Dir.glob(pattern)` for `*` and `**/` patterns: sorted per directory,
/// hidden entries skipped, symlinked directories not followed by `**`.
fn glob_files(pattern: &str) -> Result<Vec<String>> {
    let segments: Vec<&str> = pattern.split('/').collect();
    let mut out = vec![];
    walk(String::new(), &segments, &mut out)?;
    Ok(out)
}

fn walk(dir: String, segments: &[&str], out: &mut Vec<String>) -> Result<()> {
    let Some((seg, rest)) = segments.split_first() else { return Ok(()) };
    let join = |name: &str| if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
    if !seg.contains('*') {
        let path = join(seg);
        if rest.is_empty() {
            if Path::new(&path).exists() {
                out.push(path);
            }
        } else if Path::new(&path).is_dir() {
            walk(path, rest, out)?;
        }
        return Ok(());
    }
    let list = if dir.is_empty() { "." } else { dir.as_str() };
    let mut entries: Vec<(String, fs::FileType)> = match fs::read_dir(list) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.file_type().ok()?)))
            .filter(|(name, _)| !name.starts_with('.'))
            .collect(),
        Err(_) => return Ok(()),
    };
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if *seg == "**" {
        // zero directories, then each real (non-symlink) subdirectory
        walk(dir.clone(), rest, out)?;
        for (name, ty) in &entries {
            if ty.is_dir() {
                walk(join(name), segments, out)?;
            }
        }
        return Ok(());
    }
    for (name, _) in &entries {
        if wildcard(seg, name) {
            let path = join(name);
            if rest.is_empty() {
                out.push(path);
            } else if Path::new(&path).is_dir() {
                walk(path, rest, out)?;
            }
        }
    }
    Ok(())
}

/// fnmatch with `*` only.
fn wildcard(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, tail)) => {
            let Some(rest) = name.strip_prefix(head) else { return false };
            (0..=rest.len()).filter(|&i| rest.is_char_boundary(i)).any(|i| wildcard(tail, &rest[i..]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_like_the_gem() {
        let src = "a\n/* @styleguide Big Buttons\n\nSome *prose*.\n\n```html\n<b>x</b>\n```\n*/\n/*\n @styleguide Two\nx */";
        let found: Vec<_> = extractor().captures_iter(src).map(|m| (m[1].to_string(), m[2].trim().to_string())).collect();
        assert_eq!(found, [("Big Buttons".into(), "Some *prose*.\n\n```html\n<b>x</b>\n```".into()), ("Two".into(), "x".into())]);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*.scss", "_a.scss"));
        assert!(!wildcard("*.scss", "_a.css"));
    }
}
