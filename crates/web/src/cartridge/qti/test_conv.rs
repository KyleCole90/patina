//! Qti::AssessmentTestConverter and Qti::RespondusSettings.
use super::html::{collect_text, sanitize_html_str};
use super::{QtiOpts, answer_id, parse_xml};
use roxmltree::Node;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

pub fn parse_time_limit(raw: &str) -> i64 {
    let s = raw.trim();
    if s.is_empty() {
        return 0;
    }
    let mut chars = s.chars();
    let first = chars.next().unwrap().to_ascii_lowercase();
    let rest = chars.as_str();
    match first {
        'd' => 24 * 60 * ruby_to_i(rest),
        'h' => 60 * ruby_to_i(rest),
        'm' => ruby_to_i(rest),
        _ => ruby_to_i(s) / 60,
    }
}

pub fn parse_pick_count(section: Node<'_, '_>) -> Option<i64> {
    let select_node = section
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "selection")?;
    let val = select_node.attribute("select")?.trim();
    if !val.is_empty() && val.bytes().all(|b| b.is_ascii_digit()) {
        val.parse::<i64>().ok()
    } else {
        None
    }
}

fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if (i == 0 && (c == '-' || c == '+')) || c.is_ascii_digit() {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    s[..end].parse::<i64>().unwrap_or(0)
}

fn ruby_to_f(s: &str) -> f64 {
    let s = s.trim_start();
    let mut end = 0;
    let mut dot = false;
    for (i, c) in s.char_indices() {
        if (i == 0 && (c == '-' || c == '+')) || c.is_ascii_digit() {
            end = i + c.len_utf8();
        } else if c == '.' && !dot {
            dot = true;
            end = i + 1;
        } else {
            break;
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}

fn inst_field<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.tag_name().name() == "instructureField" && n.attribute("name") == Some(name))
        .and_then(|n| n.attribute("value"))
}

fn convert_weight_to_points(weight: &str, flavor: Option<&str>) -> f64 {
    let mut w = ruby_to_f(weight);
    if flavor == Some("webct") {
        w *= 100.0;
    }
    w
}

pub fn convert_assessment_test(
    manifest_resource: Option<Node<'_, '_>>,
    test_xml: &str,
    opts: &QtiOpts,
    converted_questions: &[Value],
) -> Option<Value> {
    let mut quiz = Map::new();
    quiz.insert("questions".into(), json!([]));
    quiz.insert("quiz_type".into(), Value::Null);
    quiz.insert("question_count".into(), json!(0));

    if let Some(res) = manifest_resource {
        if let Some(md) = res
            .descendants()
            .find(|n| n.tag_name().name() == "instructureMetadata")
        {
            if let Some(v) = inst_field(md, "show_score") {
                quiz.insert("show_score".into(), json!(v.to_ascii_lowercase().contains("true")));
            }
            if let Some(v) = inst_field(md, "quiz_type").or_else(|| inst_field(md, "bb8_assessment_type")) {
                let low = v.to_ascii_lowercase();
                if low.contains("pool") {
                    return None;
                }
                if low.contains("examination") || low.contains("test") || low.contains("quiz") {
                    quiz.insert("quiz_type".into(), json!("assignment"));
                }
            }
            if let Some(v) = inst_field(md, "which_attempt_to_keep") {
                if v.to_ascii_lowercase().contains("last") {
                    quiz.insert("which_attempt_to_keep".into(), json!("keep_latest"));
                }
            }
            if let Some(v) = inst_field(md, "max_score") {
                quiz.insert("points_possible".into(), json!(v));
            }
            if let Some(v) = inst_field(md, "bb8_object_id") {
                quiz.insert("alternate_migration_id".into(), json!(v));
            }
        }
    }

    let doc = match parse_xml(test_xml) {
        Ok(d) => d,
        Err(e) => {
            quiz.insert("qti_error".into(), json!(format!("Error converting QTI quiz: {e}")));
            return Some(Value::Object(quiz));
        }
    };
    let root = doc.root_element();
    let title = root
        .descendants()
        .find(|n| n.tag_name().name() == "assessmentTest")
        .and_then(|n| n.attribute("title"));
    let ident = root
        .descendants()
        .find(|n| n.tag_name().name() == "assessmentTest")
        .and_then(|n| n.attribute("identifier"));
    if let Some(t) = title {
        quiz.insert("title".into(), json!(t));
        quiz.insert("quiz_name".into(), json!(t));
    } else {
        quiz.insert("title".into(), Value::Null);
        quiz.insert("quiz_name".into(), Value::Null);
    }
    quiz.insert(
        "migration_id".into(),
        ident.map(|s| json!(s)).unwrap_or(Value::Null),
    );
    if let Some(limit) = root
        .descendants()
        .find(|n| n.tag_name().name() == "timeLimits")
        .and_then(|n| n.attribute("maxTime"))
    {
        quiz.insert("time_limit".into(), json!(parse_time_limit(limit)));
    }

    let part = root
        .descendants()
        .find(|n| n.tag_name().name() == "testPart" && n.attribute("identifier") == Some("BaseTestPart"))
        .or_else(|| root.descendants().find(|n| n.tag_name().name() == "testPart"));

    let mut used_ids = HashSet::new();
    if let Some(part_node) = part {
        if let Some(ctrl) = part_node
            .descendants()
            .find(|n| n.tag_name().name() == "itemSessionControl")
        {
            if let Some(max) = ctrl.attribute("maxAttempts") {
                let n = if max.to_ascii_lowercase().contains("unlimited") {
                    -1
                } else {
                    let parsed = ruby_to_i(max);
                    if parsed >= 1 { parsed } else { -1 }
                };
                quiz.insert("allowed_attempts".into(), json!(n));
            }
            if let Some(show) = ctrl.attribute("showSolution") {
                quiz.insert(
                    "show_correct_answers".into(),
                    json!(show.eq_ignore_ascii_case("true")),
                );
            }
        }
        process_section(part_node, &mut quiz, opts, converted_questions, &mut used_ids);
    } else {
        quiz.insert(
            "qti_error".into(),
            json!("Instructure doesn't support QTI importing from this source."),
        );
    }

    if let Some(meta) = root
        .descendants()
        .find(|n| n.tag_name().name() == "instructureMetadata")
    {
        if let Some(pw) = inst_field(meta, "password") {
            quiz.insert("access_code".into(), json!(pw));
        }
        if let Some(aid) = inst_field(meta, "assignment_identifierref") {
            quiz.insert("assignment_migration_id".into(), json!(aid));
        }
        if opts.flavor.as_deref() == Some("d2l") {
            if let Some(intro) = inst_field(meta, "d2l_intro_message") {
                let id = answer_id(&mut used_ids).unwrap_or(1);
                if let Some(arr) = quiz.get_mut("questions").and_then(Value::as_array_mut) {
                    arr.insert(
                        0,
                        json!({"question_type":"text_only_question","question_text":intro,"migration_id":id}),
                    );
                }
            }
            if let Some(html) = inst_field(meta, "assessment_rubric_html") {
                let desc = sanitize_html_str(html, &opts.file_path_map, &opts.sorted_paths, false);
                if !desc.is_empty() {
                    quiz.insert("description".into(), json!(desc));
                }
            }
        }
    }

    if quiz.get("quiz_type").and_then(Value::as_str) == Some("assignment") {
        let pts = quiz.get("points_possible").cloned().unwrap_or(Value::Null);
        let mut grading = Map::new();
        grading.insert("migration_id".into(), quiz.get("migration_id").cloned().unwrap_or(Value::Null));
        grading.insert("points_possible".into(), pts.clone());
        grading.insert("weight".into(), Value::Null);
        grading.insert("due_date".into(), Value::Null);
        grading.insert("title".into(), quiz.get("title").cloned().unwrap_or(Value::Null));
        if !pts.is_null() {
            grading.insert("grade_type".into(), json!("numeric"));
        }
        quiz.insert("grading".into(), Value::Object(grading));
    }

    Some(Value::Object(quiz))
}

fn process_section(
    section: Node<'_, '_>,
    quiz: &mut Map<String, Value>,
    opts: &QtiOpts,
    converted_questions: &[Value],
    used_ids: &mut HashSet<u32>,
) {
    if let Some(shuffle) = section
        .descendants()
        .find(|n| n.tag_name().name() == "ordering")
        .and_then(|n| n.attribute("shuffle"))
    {
        if shuffle.to_ascii_lowercase().contains("true") {
            quiz.insert("shuffle_answers".into(), json!(true));
        }
    }

    let pick_count = parse_pick_count(section);
    let mut group: Option<Map<String, Value>> = pick_count.map(|select| {
        let mut g = Map::new();
        g.insert("questions".into(), json!([]));
        g.insert("pick_count".into(), json!(select));
        g.insert("question_type".into(), json!("question_group"));
        g.insert(
            "title".into(),
            section
                .attribute("title")
                .map(|s| json!(s))
                .unwrap_or(Value::Null),
        );
        if let Some(w) = section
            .descendants()
            .find(|n| n.tag_name().name() == "weight")
            .and_then(|n| n.attribute("value"))
        {
            g.insert(
                "question_points".into(),
                json!(convert_weight_to_points(w, opts.flavor.as_deref())),
            );
        }
        if let Some(ppi) = section
            .descendants()
            .find(|n| n.tag_name().name() == "points_per_item")
        {
            let txt = collect_text(ppi);
            if !txt.trim().is_empty() {
                g.insert("question_points".into(), json!(ruby_to_f(txt.trim())));
            }
        }
        let bank_refs: Vec<String> = section
            .descendants()
            .filter(|n| n.tag_name().name() == "sourcebank_ref")
            .map(|n| {
                let raw = collect_text(n).trim().to_string();
                opts.alt_bank_id_map
                    .get(&raw)
                    .cloned()
                    .unwrap_or(raw)
            })
            .collect();
        if bank_refs.len() > 1 {
            g.insert("question_bank_migration_ids".into(), json!(bank_refs));
        } else if bank_refs.len() == 1 {
            g.insert("question_bank_migration_id".into(), json!(bank_refs[0]));
        }
        if let Some(ctx) = section
            .descendants()
            .find(|n| n.tag_name().name() == "sourcebank_context")
        {
            let v = collect_text(ctx).trim().to_string();
            if !v.is_empty() {
                g.insert("question_bank_context".into(), json!(v));
            }
        }
        if let Some(ext) = section
            .descendants()
            .find(|n| n.tag_name().name() == "sourcebank_is_external")
        {
            let v = collect_text(ext).trim().eq_ignore_ascii_case("true");
            if v {
                g.insert("question_bank_is_external".into(), json!(true));
            }
        }
        let mig_id = match section.attribute("identifier") {
            Some(s) if !s.is_empty() => json!(s),
            _ => json!(answer_id(used_ids).unwrap_or(1)),
        };
        g.insert("migration_id".into(), mig_id);
        g
    });

    if section
        .attribute("visible")
        .is_some_and(|v| v.to_ascii_lowercase().contains("true"))
    {
        if let Some(title) = section.attribute("title") {
            let id = answer_id(used_ids).unwrap_or(1);
            if let Some(arr) = quiz.get_mut("questions").and_then(Value::as_array_mut) {
                arr.push(json!({
                    "question_type": "text_only_question",
                    "question_text": title,
                    "migration_id": id
                }));
            }
        }
    }

    for child in section.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "assessmentSection" => {
                process_section(child, quiz, opts, converted_questions, used_ids);
            }
            "assessmentItemRef" => {
                let mut q = Map::new();
                q.insert("question_type".into(), json!("question_reference"));
                let mut mid = child
                    .attribute("identifier")
                    .unwrap_or_default()
                    .replace(':', "-");
                if opts.flavor.as_deref() == Some("d2l") {
                    if let Some(lbl) = child.attribute("label").filter(|s| !s.is_empty()) {
                        mid = lbl.to_string();
                    }
                }
                q.insert("migration_id".into(), json!(mid));
                if let Some(w) = child
                    .descendants()
                    .find(|n| n.tag_name().name() == "weight")
                    .and_then(|n| n.attribute("value"))
                {
                    q.insert(
                        "points_possible".into(),
                        json!(convert_weight_to_points(w, opts.flavor.as_deref())),
                    );
                }
                let qc = quiz.get("question_count").and_then(Value::as_i64).unwrap_or(0) + 1;
                quiz.insert("question_count".into(), json!(qc));
                if let Some(ref mut g) = group {
                    g.get_mut("questions")
                        .and_then(Value::as_array_mut)
                        .unwrap()
                        .push(Value::Object(q));
                } else {
                    quiz.get_mut("questions")
                        .and_then(Value::as_array_mut)
                        .unwrap()
                        .push(Value::Object(q));
                }
            }
            _ => {}
        }
    }

    if let Some(mut g) = group {
        let g_questions = g
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if pick_count.is_some_and(|s| s > 0)
            && g.get("question_points").is_none()
            && !g_questions.is_empty()
            && !converted_questions.is_empty()
        {
            let mids: Vec<&str> = g_questions
                .iter()
                .filter_map(|q| q["migration_id"].as_str())
                .collect();
            let matched: Vec<&Value> = converted_questions
                .iter()
                .filter(|q| q["migration_id"].as_str().is_some_and(|m| mids.contains(&m)))
                .collect();
            if matched.len() == g_questions.len() {
                if let Some(pts) = matched.first().and_then(|q| q["points_possible"].as_f64()) {
                    if pts > 0.0
                        && matched
                            .iter()
                            .all(|q| q["points_possible"].as_f64() == Some(pts))
                    {
                        g.insert("question_points".into(), json!(pts));
                    }
                }
            }
        }
        g.entry("question_points".to_string())
            .or_insert_with(|| json!(1));

        let multi_banks = g
            .get("question_bank_migration_ids")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let arr = quiz.get_mut("questions").and_then(Value::as_array_mut).unwrap();
        if !multi_banks.is_empty() && g_questions.is_empty() {
            let base_id = g
                .get("migration_id")
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            for bank in multi_banks {
                if let Some(bid) = bank.as_str() {
                    let mut copy = g.clone();
                    copy.insert("migration_id".into(), json!(format!("{base_id}_{bid}")));
                    copy.insert("question_bank_migration_id".into(), json!(bid));
                    arr.push(Value::Object(copy));
                }
            }
        } else if !g_questions.is_empty() || g.contains_key("question_bank_migration_id") {
            arr.push(Value::Object(g));
        }
    }
}

pub fn apply_respondus_settings(settings_xml: &str, assessment: &mut Value) {
    let Ok(doc) = parse_xml(settings_xml) else {
        return;
    };
    let root = doc.root_element();
    let setting = |name: &str| -> Option<String> {
        root.descendants()
            .find(|n| n.tag_name().name() == "setting" && n.attribute("name") == Some(name))
            .map(|n| collect_text(n))
    };
    if setting("hasSettings").as_deref() != Some("true") {
        return;
    }
    let Some(obj) = assessment.as_object_mut() else {
        return;
    };
    if let Some(v) = setting("instructions") {
        obj.insert("description".into(), json!(v));
    }
    if let Some(v) = setting("attempts") {
        obj.insert(
            "allowed_attempts".into(),
            json!(if v == "unlimited" { -1 } else { ruby_to_i(&v) }),
        );
    }
    if let Some(v) = setting("timeLimit") {
        obj.insert(
            "time_limit".into(),
            if v == "unlimited" {
                Value::Null
            } else {
                json!(ruby_to_f(&v))
            },
        );
    }
    let read_time = |v: &str| -> Value {
        if v == "unlimited" {
            Value::Null
        } else {
            chrono::DateTime::from_timestamp(ruby_to_i(v), 0)
                .map(|dt| json!(dt.to_rfc3339()))
                .unwrap_or(Value::Null)
        }
    };
    for (k, s) in [
        ("unlock_at", "availableFrom"),
        ("lock_at", "availableTo"),
        ("due_at", "dueDate"),
    ] {
        if let Some(v) = setting(s) {
            obj.insert(k.into(), read_time(&v));
        }
    }
    if let Some(v) = setting("password") {
        obj.insert("access_code".into(), json!(v));
    }
    if let Some(v) = setting("ipRestriction") {
        obj.insert(
            "ip_filter".into(),
            if v == "unlimited" { Value::Null } else { json!(v) },
        );
    }
    if let Some(v) = setting("shuffleAnswers") {
        obj.insert("shuffle_answers".into(), json!(v == "true"));
    }
    if setting("publishNow").as_deref() == Some("true") {
        let title = obj.get("title").cloned().unwrap_or(Value::Null);
        obj.insert("available".into(), json!(true));
        obj.insert(
            "assignment".into(),
            json!({"title": title, "submission_types": "online_quiz"}),
        );
    }
    let fb: Vec<String> = setting("feedbackOptions")
        .unwrap_or_default()
        .split(',')
        .map(str::to_string)
        .collect();
    if fb.iter().any(|s| s == "showResults" || s == "all") {
        obj.insert(
            "hide_results".into(),
            if fb.iter().any(|s| s == "lastAttemptOnly") {
                json!("until_after_last_attempt")
            } else {
                json!({"never": "1"})
            },
        );
    } else if fb.iter().any(|s| s == "none") {
        obj.insert("hide_results".into(), json!("always"));
    }
    let ldb: Vec<String> = setting("lockDownBrowser")
        .unwrap_or_default()
        .split(',')
        .map(str::to_string)
        .collect();
    if ldb.iter().any(|s| s == "assessment") {
        obj.insert("require_lockdown_browser".into(), json!(true));
    }
    if ldb.iter().any(|s| s == "results") {
        obj.insert("require_lockdown_browser_for_results".into(), json!(true));
    }
    if let Some(v) = setting("attemptGrading") {
        let val = match v.as_str() {
            "last" => json!("keep_latest"),
            "highest" => json!("keep_highest"),
            _ => Value::Null,
        };
        obj.insert("scoring_policy".into(), val);
    }
}

pub fn convert_files_from_manifest(manifest: &str) -> Result<Vec<String>, String> {
    let doc = parse_xml(manifest)?;
    let root = doc.root_element();
    let res_hrefs: Vec<&str> = root
        .descendants()
        .filter(|n| n.tag_name().name() == "resource")
        .filter_map(|n| n.attribute("href"))
        .collect();
    let mut out = Vec::new();
    for file in root.descendants().filter(|n| n.tag_name().name() == "file") {
        if let Some(href) = file.attribute("href") {
            if !res_hrefs.contains(&href) {
                out.push(super::html::pct_unescape(href));
            }
        }
    }
    Ok(out)
}

pub fn build_file_map(
    files: &[String],
    id_prepender: Option<&str>,
) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    for att in files {
        let mut mig_id = canvas_web_core::file_store::md5_hex(att.as_bytes());
        if let Some(p) = id_prepender.filter(|s| !s.is_empty()) {
            mig_id = format!("{p}_{mig_id}");
        }
        let path_name = att.strip_prefix("web_resources/").unwrap_or(att);
        map.insert(
            mig_id.clone(),
            json!({
                "migration_id": mig_id,
                "path_name": path_name
            }),
        );
    }
    map
}
