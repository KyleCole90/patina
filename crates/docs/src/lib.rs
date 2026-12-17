pub mod data_services;
pub mod html;
pub mod markdown;
pub mod openapi;
pub mod permissions;
pub mod rdoc;
pub mod routes;
pub mod scope_mapper;
pub mod swagger;
pub mod url_mappings;
pub mod util;
pub mod yard;

use crate::yard::YardClass;
use indexmap::IndexMap;
use std::path::Path;

/// `rake doc:api`: HTML by default, Markdown with `OUTPUT_FORMAT=markdown`,
/// internal APIs with `INCLUDE_INTERNAL_API_DOCS=true`. Writes under `repo_root`.
pub fn run_doc_api(repo_root: &Path) -> Result<(), String> {
    let markdown = std::env::var("OUTPUT_FORMAT").is_ok_and(|f| f == "markdown");
    let show_internal = std::env::var("INCLUDE_INTERNAL_API_DOCS").is_ok_and(|v| v == "true");
    let doc_dir = if markdown { "public/doc/api_md" } else { "public/doc/api" };
    let route_table = routes::RouteTable::load_from_repo(repo_root, "development")?;
    let reg = yard::YardRegistry::parse_api_docs(repo_root)?;
    let ds = data_services::DataServicesData::load(repo_root)?;
    let perms = permissions::PermissionsData::load(repo_root)?;
    let lib_schemas = yard::load_lib_doc_schemas(repo_root);
    if markdown {
        let opts = markdown::MarkdownGenOptions {
            repo_root,
            output_dir: &repo_root.join(doc_dir),
            scope_mapper_root: repo_root,
            show_internal,
        };
        markdown::generate_markdown_docs(&opts, &reg, &route_table, &ds, &perms, &lib_schemas)?;
    } else {
        let opts = html::HtmlGenOptions {
            repo_root,
            output_dir: &repo_root.join(doc_dir),
            api_md_dir: &repo_root.join("public/doc/api_md"),
            scope_mapper_root: repo_root,
            show_internal,
            timestamp: None,
        };
        html::generate_html_docs(&opts, &reg, &route_table, &ds, &perms, &lib_schemas)?;
    }
    println!("API Documentation successfully generated in {doc_dir}");
    println!("See {doc_dir}/{}", if markdown { "Readme.md" } else { "index.html" });
    Ok(())
}

/// `rake doc:openapi[output_path]`, defaulting to `public/doc/openapi/canvas.openapi.yaml`.
pub fn run_doc_openapi(repo_root: &Path, output_path: Option<&Path>) -> Result<(), String> {
    let output = repo_root.join(output_path.unwrap_or(Path::new("public/doc/openapi/canvas.openapi.yaml")));
    openapi::run(repo_root, &output)
}

/// Group API classes by their first `@API` tag text and sort case-insensitively.
pub fn group_resources<'a>(classes: &[&'a YardClass]) -> Vec<(String, Vec<&'a YardClass>)> {
    let mut map: IndexMap<String, Vec<&'a YardClass>> = IndexMap::new();
    for &c in classes {
        if let Some(api_tag) = c.tag("API") {
            map.entry(api_tag.text.clone()).or_default().push(c);
        }
    }
    let mut list: Vec<(String, Vec<&'a YardClass>)> = map.into_iter().collect();
    list.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    list
}

#[cfg(test)]
mod aux_tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap()
    }

    fn diff_dirs(ref_dir: &Path, got_dir: &Path, label: &str) {
        let mut ref_files: Vec<String> = fs::read_dir(ref_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file() && e.file_name().to_string_lossy().ends_with(".md"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        ref_files.sort();
        let mut got_files: Vec<String> = fs::read_dir(got_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file() && e.file_name().to_string_lossy().ends_with(".md"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        got_files.sort();
        assert_eq!(ref_files, got_files, "{label}: file list mismatch");
        let mut diffs = Vec::new();
        for f in &ref_files {
            let r = fs::read_to_string(ref_dir.join(f)).unwrap();
            let g = fs::read_to_string(got_dir.join(f)).unwrap();
            if r != g {
                let first_diff = r
                    .lines()
                    .zip(g.lines())
                    .enumerate()
                    .find(|(_, (a, b))| a != b);
                diffs.push(format!(
                    "{f}: len ref={} got={}, first_diff={:?}",
                    r.len(),
                    g.len(),
                    first_diff
                ));
            }
        }
        assert!(
            diffs.is_empty(),
            "{label} had {} file diffs:\n{}",
            diffs.len(),
            diffs[..diffs.len().min(10)].join("\n")
        );
    }

    #[test]
    fn aux_generators_match_ruby_reference_byte_for_byte() {
        let ref_base = Path::new("/scratch/wave29/tool-docs/ref");
        if !ref_base.exists() {
            return;
        }
        let repo = repo_root();
        let tmp = PathBuf::from("/scratch/wave29/tool-docs/test_aux");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("lib")).unwrap();

        // 1. Data Services
        let ds = data_services::DataServicesData::load(&repo).unwrap();
        ds.write_markdown_pages(&tmp).unwrap();
        diff_dirs(
            &ref_base.join("data_services_dynamic_html"),
            &tmp.join("doc/api/data_services/md/dynamic"),
            "data_services",
        );

        // 2. Permissions (html & md)
        let perms = permissions::PermissionsData::load(&repo).unwrap();
        perms.write_markdown_pages(&tmp, "html").unwrap();
        diff_dirs(
            &ref_base.join("permissions_dynamic_html"),
            &tmp.join("doc/api/permissions/md/dynamic"),
            "permissions_html",
        );
        let _ = fs::remove_dir_all(tmp.join("doc/api/permissions"));
        perms.write_markdown_pages(&tmp, "md").unwrap();
        diff_dirs(
            &ref_base.join("permissions_dynamic_md"),
            &tmp.join("doc/api/permissions/md/dynamic"),
            "permissions_md",
        );

        // 3. Scope mapper
        let reg = yard::YardRegistry::parse_api_docs(&repo).unwrap();
        let api_classes = reg.api_classes(false);
        let resources = group_resources(&api_classes);
        scope_mapper::generate_scope_mapper(&tmp, &resources).unwrap();
        let ref_sm = fs::read_to_string(ref_base.join("api_scope_mapper_html.rb")).unwrap();
        let got_sm = fs::read_to_string(tmp.join("lib/api_scope_mapper.rb")).unwrap();
        assert_eq!(ref_sm, got_sm, "api_scope_mapper.rb mismatch");

        // 4. TOC & URL mappings
        let toc = url_mappings::render_toc(&resources, &ds, &perms);
        let ref_toc = fs::read_to_string(ref_base.join("api_md/toc.md")).unwrap();
        if ref_toc != toc {
            let first = ref_toc.lines().zip(toc.lines()).enumerate().find(|(_, (a, b))| a != b);
            panic!("toc.md mismatch: ref_len={} got_len={} first={:?}", ref_toc.len(), toc.len(), first);
        }

        let um_out = tmp.join("url_mappings.json");
        url_mappings::generate_url_mappings(&toc, &um_out).unwrap();
        let ref_um = fs::read_to_string(ref_base.join("api_html_api_md/url_mappings.json")).unwrap();
        let got_um = fs::read_to_string(&um_out).unwrap();
        assert_eq!(ref_um, got_um, "url_mappings.json mismatch");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn swagger_json_matches_ruby_reference_byte_for_byte() {
        let ref_dir = Path::new("/scratch/wave29/tool-docs/ref/api_html");
        if !ref_dir.exists() {
            return;
        }
        let repo = repo_root();
        let tmp = PathBuf::from("/scratch/wave29/tool-docs/test_swagger");
        let _ = fs::remove_dir_all(&tmp);

        let route_table = routes::RouteTable::load_from_repo(&repo, "development").unwrap();
        let reg = yard::YardRegistry::parse_api_docs(&repo).unwrap();
        let api_classes = reg.api_classes(false);
        let resources = group_resources(&api_classes);
        let lib_schemas = yard::load_lib_doc_schemas(&repo);

        swagger::generate_swagger_json(&repo, &tmp, &resources, &route_table, &lib_schemas).unwrap();

        let mut ref_files: Vec<String> = fs::read_dir(ref_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        ref_files.sort();
        let mut got_files: Vec<String> = fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        got_files.sort();
        assert_eq!(ref_files, got_files, "swagger json file list mismatch");

        let mut diffs = Vec::new();
        for f in &ref_files {
            let r = fs::read_to_string(ref_dir.join(f)).unwrap();
            let g = fs::read_to_string(tmp.join(f)).unwrap();
            if r != g {
                let first = r.lines().zip(g.lines()).enumerate().find(|(_, (a, b))| a != b);
                diffs.push(format!("{f}: ref={} got={} first={first:?}", r.len(), g.len()));
            }
        }
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            diffs.is_empty(),
            "Swagger 1.2 JSON had {} file diffs (of {}):\n{}",
            diffs.len(),
            ref_files.len(),
            diffs[..diffs.len().min(15)].join("\n")
        );
    }

    fn collect_all_rel_files(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_all_rel_files(base, &p, out);
            } else if p.is_file() {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
            }
        }
    }

    fn normalize_ts(s: &str) -> String {
        let re = regex::Regex::new(r"Generated on [^<]+<br>").unwrap();
        re.replace_all(s, "Generated on <TIMESTAMP><br>").into_owned()
    }

    #[test]
    fn full_html_docs_diff() {
        let ref_dir = Path::new("/scratch/wave29/tool-docs/ref/api_html");
        if !ref_dir.exists() {
            return;
        }
        let repo = repo_root();
        let tmp = PathBuf::from("/scratch/wave29/tool-docs/test_html");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("lib")).unwrap();
        let out_dir = tmp.join("public/doc/api");
        let md_dir = tmp.join("public/doc/api_md");

        let route_table = routes::RouteTable::load_from_repo(&repo, "development").unwrap();
        let reg = yard::YardRegistry::parse_api_docs(&repo).unwrap();
        let ds = data_services::DataServicesData::load(&repo).unwrap();
        let perms = permissions::PermissionsData::load(&repo).unwrap();
        let lib_schemas = yard::load_lib_doc_schemas(&repo);

        html::generate_html_docs(
            &html::HtmlGenOptions {
                repo_root: &repo,
                output_dir: &out_dir,
                api_md_dir: &md_dir,
                scope_mapper_root: &tmp,
                show_internal: false,
                timestamp: Some("<TIMESTAMP>".to_string()),
            },
            &reg,
            &route_table,
            &ds,
            &perms,
            &lib_schemas,
        )
        .unwrap();

        let mut ref_files = Vec::new();
        collect_all_rel_files(ref_dir, ref_dir, &mut ref_files);
        ref_files.sort();
        let mut got_files = Vec::new();
        collect_all_rel_files(&out_dir, &out_dir, &mut got_files);
        got_files.sort();
        assert_eq!(ref_files, got_files, "HTML file list mismatch");

        let mut exact = 0usize;
        let mut diffs = Vec::new();
        for f in &ref_files {
            let rb = fs::read(ref_dir.join(f)).unwrap();
            let gb = fs::read(out_dir.join(f)).unwrap();
            if rb == gb {
                exact += 1;
                continue;
            }
            if f.ends_with(".html") {
                let rs = normalize_ts(&String::from_utf8_lossy(&rb));
                let gs = normalize_ts(&String::from_utf8_lossy(&gb));
                if rs == gs {
                    exact += 1;
                    continue;
                }
                let first = rs
                    .lines()
                    .zip(gs.lines())
                    .enumerate()
                    .find(|(_, (a, b))| a != b);
                diffs.push(format!("{f}: ref={} got={} first={first:?}", rs.len(), gs.len()));
            } else {
                diffs.push(format!("{f}: binary/text len ref={} got={}", rb.len(), gb.len()));
            }
        }
        eprintln!("HTML exact match: {exact} / {} ({} diffs)", ref_files.len(), diffs.len());
        assert!(
            diffs.is_empty(),
            "HTML had {} diffs (exact {}/{}):\n{}",
            diffs.len(),
            exact,
            ref_files.len(),
            diffs[..diffs.len().min(20)].join("\n")
        );
    }

    #[test]
    fn full_markdown_docs_diff() {
        let ref_dir = Path::new("/scratch/wave29/tool-docs/ref/api_md");
        if !ref_dir.exists() {
            return;
        }
        let repo = repo_root();
        let tmp = PathBuf::from("/scratch/wave29/tool-docs/test_md");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("lib")).unwrap();
        let out_dir = tmp.join("public/doc/api_md");

        let route_table = routes::RouteTable::load_from_repo(&repo, "development").unwrap();
        let reg = yard::YardRegistry::parse_api_docs(&repo).unwrap();
        let ds = data_services::DataServicesData::load(&repo).unwrap();
        let perms = permissions::PermissionsData::load(&repo).unwrap();
        let lib_schemas = yard::load_lib_doc_schemas(&repo);

        markdown::generate_markdown_docs(
            &markdown::MarkdownGenOptions {
                repo_root: &repo,
                output_dir: &out_dir,
                scope_mapper_root: &tmp,
                show_internal: false,
            },
            &reg,
            &route_table,
            &ds,
            &perms,
            &lib_schemas,
        )
        .unwrap();

        let mut ref_files = Vec::new();
        collect_all_rel_files(ref_dir, ref_dir, &mut ref_files);
        ref_files.sort();
        let mut got_files = Vec::new();
        collect_all_rel_files(&out_dir, &out_dir, &mut got_files);
        got_files.sort();
        assert_eq!(ref_files, got_files, "Markdown file list mismatch");

        let mut exact = 0usize;
        let mut diffs = Vec::new();
        for f in &ref_files {
            let rb = fs::read(ref_dir.join(f)).unwrap();
            let gb = fs::read(out_dir.join(f)).unwrap();
            if rb == gb {
                exact += 1;
                continue;
            }
            let rs = String::from_utf8_lossy(&rb);
            let gs = String::from_utf8_lossy(&gb);
            let first = rs
                .lines()
                .zip(gs.lines())
                .enumerate()
                .find(|(_, (a, b))| a != b);
            diffs.push(format!("{f}: ref={} got={} first={first:?}", rs.len(), gs.len()));
        }
        eprintln!("MD exact match: {exact} / {} ({} diffs)", ref_files.len(), diffs.len());
        assert!(
            diffs.is_empty(),
            "Markdown had {} diffs (exact {}/{}):\n{}",
            diffs.len(),
            exact,
            ref_files.len(),
            diffs[..diffs.len().min(20)].join("\n")
        );
    }

    #[test]
    fn full_html_internal_docs_diff() {
        let ref_dir = Path::new("/scratch/wave29/tool-docs/ref/api_html_internal");
        if !ref_dir.exists() {
            return;
        }
        let repo = repo_root();
        let tmp = PathBuf::from("/scratch/wave29/tool-docs/test_html_internal");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("lib")).unwrap();
        let out_dir = tmp.join("public/doc/api");
        let md_dir = tmp.join("public/doc/api_md");

        let route_table = routes::RouteTable::load_from_repo(&repo, "development").unwrap();
        let reg = yard::YardRegistry::parse_api_docs(&repo).unwrap();
        let ds = data_services::DataServicesData::load(&repo).unwrap();
        let perms = permissions::PermissionsData::load(&repo).unwrap();
        let lib_schemas = yard::load_lib_doc_schemas(&repo);

        html::generate_html_docs(
            &html::HtmlGenOptions {
                repo_root: &repo,
                output_dir: &out_dir,
                api_md_dir: &md_dir,
                scope_mapper_root: &tmp,
                show_internal: true,
                timestamp: Some("<TIMESTAMP>".to_string()),
            },
            &reg,
            &route_table,
            &ds,
            &perms,
            &lib_schemas,
        )
        .unwrap();

        let mut ref_files = Vec::new();
        collect_all_rel_files(ref_dir, ref_dir, &mut ref_files);
        ref_files.sort();
        let mut got_files = Vec::new();
        collect_all_rel_files(&out_dir, &out_dir, &mut got_files);
        got_files.sort();
        assert_eq!(ref_files, got_files, "Internal HTML file list mismatch");

        let mut exact = 0usize;
        let mut diffs = Vec::new();
        for f in &ref_files {
            let rb = fs::read(ref_dir.join(f)).unwrap();
            let gb = fs::read(out_dir.join(f)).unwrap();
            if rb == gb {
                exact += 1;
                continue;
            }
            if f.ends_with(".html") {
                let rs = normalize_ts(&String::from_utf8_lossy(&rb));
                let gs = normalize_ts(&String::from_utf8_lossy(&gb));
                if rs == gs {
                    exact += 1;
                    continue;
                }
                let first = rs
                    .lines()
                    .zip(gs.lines())
                    .enumerate()
                    .find(|(_, (a, b))| a != b);
                diffs.push(format!("{f}: ref={} got={} first={first:?}", rs.len(), gs.len()));
            } else {
                diffs.push(format!("{f}: binary/text len ref={} got={}", rb.len(), gb.len()));
            }
        }
        eprintln!("HTML internal exact match: {exact} / {} ({} diffs)", ref_files.len(), diffs.len());
        assert!(
            diffs.is_empty(),
            "Internal HTML had {} diffs (exact {}/{}):\n{}",
            diffs.len(),
            exact,
            ref_files.len(),
            diffs[..diffs.len().min(20)].join("\n")
        );
    }
}
