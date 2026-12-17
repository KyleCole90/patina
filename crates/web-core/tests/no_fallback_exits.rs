//! Every controller exit is a named `Fallback` constant or constructor that
//! the rescue dispatcher answers. A free-text `Fallback("...")` has no
//! rescue and ends as a bare 500, so no web crate may build one.

use std::path::Path;

fn scan(dir: &Path, hits: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, hits);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                if code.contains("Fallback(") && !code.contains("pub struct Fallback(") {
                    hits.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
    }
}

#[test]
fn no_free_text_fallback_exits() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut hits = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with("web") {
            scan(&path.join("src"), &mut hits);
        }
    }
    assert!(hits.is_empty(), "free-text Fallback exits:\n{}", hits.join("\n"));
}
