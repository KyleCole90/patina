//! Native QTI 1.2 (`<questestinterop>`) converter producing the same
//! Instructure question and assessment JSON as `QTIMigrationTool` + QTI 2.1.
use super::html::{
    clear_html, collapse_ws, collect_text, sanitize_html_str, unescape_html_entities,
};
use super::{QtiOpts, answer_id, parse_xml};
use roxmltree::Node;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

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

fn find_descendant<'a, 'b>(node: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
}

fn qti_meta(node: Node<'_, '_>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for field in node
        .descendants()
        .filter(|n| n.tag_name().name() == "qtimetadatafield")
    {
        if let (Some(lbl), Some(ent)) = (
            find_descendant(field, "fieldlabel"),
            find_descendant(field, "fieldentry"),
        ) {
            map.insert(
                collect_text(lbl).trim().to_string(),
                collect_text(ent).trim().to_string(),
            );
        }
    }
    map
}

fn material_html(node: Node<'_, '_>, opts: &QtiOpts, remove_extra: bool) -> (String, String) {
    let mut parts = Vec::new();
    let mut raw_plain = String::new();
    for mat in node.children().filter(|n| n.tag_name().name() == "material") {
        let mut mat_buf = String::new();
        let mut has_html = false;
        for child in mat.descendants().filter(|n| {
            matches!(n.tag_name().name(), "mattext" | "mat_extension" | "matimage")
        }) {
            if child.tag_name().name() == "matimage" {
                if let Some(uri) = child.attribute("uri") {
                    let src = super::html::find_best_path_match(
                        uri,
                        &opts.file_path_map,
                        &opts.sorted_paths,
                    )
                    .map(|mid| format!("$CANVAS_OBJECT_REFERENCE$/attachments/{mid}"))
                    .unwrap_or_else(|| uri.to_string());
                    let img = format!(r#"<img src="{src}" alt="">"#);
                    mat_buf.push_str(&img);
                    raw_plain.push_str(&img);
                    has_html = true;
                }
                continue;
            }
            let txt = collect_text(child);
            let is_html = child
                .attribute("texttype")
                .is_some_and(|t| t.eq_ignore_ascii_case("text/html"));
            if is_html {
                has_html = true;
                mat_buf.push_str(&txt);
            } else {
                mat_buf.push_str(&canvas_web_core::redirect::html_escape(txt.trim()));
            }
            raw_plain.push_str(&txt);
        }
        if !mat_buf.is_empty() {
            let finalized = if has_html {
                sanitize_html_str(
                    &mat_buf,
                    &opts.file_path_map,
                    &opts.sorted_paths,
                    remove_extra,
                )
            } else {
                mat_buf
            };
            parts.push(finalized);
        }
    }
    let html = parts.join("\n<br/>\n");
    let plain = collapse_ws(clear_html(&raw_plain).trim());
    (plain, html)
}

pub fn convert_qti_12_xml(
    xml: &str,
    file_name: &str,
    opts: &QtiOpts,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let doc = parse_xml(xml)?;
    let root = doc.root_element();
    let mut questions = Vec::new();
    let mut assessments = Vec::new();
    let mut used_ids = HashSet::new();

    // Top-level objectbanks (question banks)
    for bank in root
        .descendants()
        .filter(|n| n.tag_name().name() == "objectbank")
    {
        let bank_id = bank.attribute("ident").map(str::to_string);
        let bank_meta = qti_meta(bank);
        let bank_title = bank_meta
            .get("bank_title")
            .cloned()
            .or_else(|| bank.attribute("title").map(str::to_string));
        for item in bank.descendants().filter(|n| n.tag_name().name() == "item") {
            let mut q = convert_qti_12_item(item, opts, &mut used_ids);
            if let Some(obj) = q.as_object_mut() {
                if let Some(ref bt) = bank_title {
                    obj.entry("question_bank_name".to_string())
                        .or_insert_with(|| json!(bt));
                }
                if let Some(ref bid) = bank_id {
                    obj.entry("question_bank_id".to_string())
                        .or_insert_with(|| json!(bid));
                }
            }
            questions.push(q);
        }
    }

    // Top-level assessments (quizzes)
    for assessment in root
        .descendants()
        .filter(|n| n.tag_name().name() == "assessment")
    {
        let fallback_id = file_name
            .trim_end_matches(".xml.qti")
            .trim_end_matches(".xml")
            .to_string();
        let ident = assessment
            .attribute("ident")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(fallback_id);
        let title = assessment.attribute("title").map(str::to_string);
        let meta = qti_meta(assessment);
        let mut quiz = Map::new();
        quiz.insert("questions".into(), json!([]));
        quiz.insert("quiz_type".into(), Value::Null);
        quiz.insert("question_count".into(), json!(0));
        quiz.insert(
            "title".into(),
            title.clone().map(|s| json!(s)).unwrap_or(Value::Null),
        );
        quiz.insert(
            "quiz_name".into(),
            title.clone().map(|s| json!(s)).unwrap_or(Value::Null),
        );
        quiz.insert("migration_id".into(), json!(ident));

        if let Some(tl) = meta.get("qmd_timelimit").filter(|s| !s.is_empty()) {
            quiz.insert("time_limit".into(), json!(super::test_conv::parse_time_limit(tl)));
        }
        if let Some(ma) = meta.get("cc_maxattempts").filter(|s| !s.is_empty()) {
            let n = if ma.to_ascii_lowercase().contains("unlimited") {
                -1
            } else {
                let p = ruby_to_i(ma);
                if p >= 1 { p } else { -1 }
            };
            quiz.insert("allowed_attempts".into(), json!(n));
        }

        let bank_mig_id = format!(
            "i{}",
            canvas_web_core::file_store::md5_hex(
                format!("{}{}", ident, title.as_deref().unwrap_or("")).as_bytes()
            )
        );

        for sec in assessment
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "section")
        {
            process_v12_section(
                sec,
                &mut quiz,
                &mut questions,
                title.as_deref(),
                Some(&bank_mig_id),
                opts,
                &mut used_ids,
            );
        }

        assessments.push(Value::Object(quiz));
    }

    // Standalone items outside assessments/objectbanks
    if assessments.is_empty() && questions.is_empty() {
        for item in root.descendants().filter(|n| n.tag_name().name() == "item") {
            questions.push(convert_qti_12_item(item, opts, &mut used_ids));
        }
    }

    Ok((questions, assessments))
}

fn process_v12_section(
    section: Node<'_, '_>,
    quiz: &mut Map<String, Value>,
    questions: &mut Vec<Value>,
    quiz_title: Option<&str>,
    quiz_bank_mig_id: Option<&str>,
    opts: &QtiOpts,
    used_ids: &mut HashSet<u32>,
) {
    let sel = section
        .children()
        .find(|c| c.tag_name().name() == "selection_ordering")
        .and_then(|so| find_descendant(so, "selection"));
    let pick_count = sel
        .and_then(|s| find_descendant(s, "selection_number"))
        .and_then(|n| collect_text(n).trim().parse::<i64>().ok());

    let mut group: Option<Map<String, Value>> = pick_count.map(|pc| {
        let mut g = Map::new();
        g.insert("questions".into(), json!([]));
        g.insert("pick_count".into(), json!(pc));
        g.insert("question_type".into(), json!("question_group"));
        g.insert(
            "title".into(),
            section
                .attribute("title")
                .map(|s| json!(s))
                .unwrap_or(Value::Null),
        );
        if let Some(s) = sel {
            if let Some(ppi) = find_descendant(s, "points_per_item") {
                g.insert("question_points".into(), json!(ruby_to_f(&collect_text(ppi))));
            }
            if let Some(sb) = find_descendant(s, "sourcebank_ref") {
                let raw = collect_text(sb).trim().to_string();
                let mapped = opts.alt_bank_id_map.get(&raw).cloned().unwrap_or(raw);
                g.insert("question_bank_migration_id".into(), json!(mapped));
            }
        }
        let mid = section
            .attribute("ident")
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
            .unwrap_or_else(|| json!(answer_id(used_ids).unwrap_or(1)));
        g.insert("migration_id".into(), mid);
        g
    });

    for ch in section.children().filter(Node::is_element) {
        match ch.tag_name().name() {
            "section" => {
                process_v12_section(
                    ch,
                    quiz,
                    questions,
                    quiz_title,
                    quiz_bank_mig_id,
                    opts,
                    used_ids,
                );
            }
            "item" => {
                let mut q = convert_qti_12_item(ch, opts, used_ids);
                let q_mid = q["migration_id"].as_str().unwrap_or_default().to_string();
                if let Some(obj) = q.as_object_mut() {
                    if !obj.contains_key("question_bank_name") {
                        if let Some(qt) = quiz_title {
                            obj.insert("question_bank_name".into(), json!(qt));
                        }
                    }
                    if !obj.contains_key("question_bank_migration_id") {
                        if let Some(bid) = quiz_bank_mig_id {
                            obj.insert("question_bank_migration_id".into(), json!(bid));
                            obj.insert("is_quiz_question_bank".into(), json!(true));
                        }
                    }
                }
                questions.push(q);
                let qc = quiz.get("question_count").and_then(Value::as_i64).unwrap_or(0) + 1;
                quiz.insert("question_count".into(), json!(qc));
                let qref = json!({
                    "question_type": "question_reference",
                    "migration_id": q_mid
                });
                if let Some(ref mut g) = group {
                    g.get_mut("questions")
                        .and_then(Value::as_array_mut)
                        .unwrap()
                        .push(qref);
                } else {
                    quiz.get_mut("questions")
                        .and_then(Value::as_array_mut)
                        .unwrap()
                        .push(qref);
                }
            }
            _ => {}
        }
    }

    if let Some(mut g) = group {
        g.entry("question_points".to_string())
            .or_insert_with(|| json!(1));
        let has_qs = g
            .get("questions")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if has_qs || g.contains_key("question_bank_migration_id") {
            quiz.get_mut("questions")
                .and_then(Value::as_array_mut)
                .unwrap()
                .push(Value::Object(g));
        }
    }
}

fn convert_qti_12_item(
    item: Node<'_, '_>,
    opts: &QtiOpts,
    used_ids: &mut HashSet<u32>,
) -> Value {
    let mut q = Map::new();
    q.insert("answers".into(), json!([]));
    q.insert("correct_comments".into(), json!(""));
    q.insert("incorrect_comments".into(), json!(""));
    q.insert("question_text".into(), json!(""));
    q.insert(
        "question_name".into(),
        item.attribute("title").map(|s| json!(s)).unwrap_or(Value::Null),
    );
    let mid = item
        .attribute("ident")
        .map(|s| s.replace(':', "-").replace("identifier=", ""))
        .filter(|s| !s.is_empty());
    q.insert(
        "migration_id".into(),
        mid.map(|s| json!(s)).unwrap_or(Value::Null),
    );

    let meta = qti_meta(item);
    let mut orig_ids: Vec<String> = meta
        .get("original_answer_ids")
        .map(|s| s.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let has_orig = !orig_ids.is_empty();

    if let Some(pts) = meta.get("points_possible") {
        q.insert("points_possible".into(), json!(ruby_to_f(pts).max(0.0)));
    }
    if let Some(aq) = meta.get("assessment_question_identifierref") {
        q.insert("assessment_question_migration_id".into(), json!(aq));
    }
    if let Some(bank) = meta.get("question_bank") {
        q.insert("question_bank_name".into(), json!(bank));
    }
    let meta_qtype = meta.get("question_type").map(String::as_str);

    // Feedback map by ident
    let mut feedbacks: HashMap<String, (String, Option<String>)> = HashMap::new();
    for fb in item
        .descendants()
        .filter(|n| n.tag_name().name() == "itemfeedback")
    {
        if let Some(fid) = fb.attribute("ident") {
            let (plain, html) = material_html(
                find_descendant(fb, "flow_mat").unwrap_or(fb),
                opts,
                true,
            );
            let html_opt = if html.contains('<') { Some(html) } else { None };
            feedbacks.insert(fid.to_string(), (plain, html_opt));
        }
    }

    // Question prompt from presentation
    let pres = find_descendant(item, "presentation");
    if let Some(p) = pres {
        let (_, html) = material_html(p, opts, false);
        if !html.is_empty() {
            q.insert("question_text".into(), json!(html));
        } else if let Some(flow) = find_descendant(p, "flow") {
            let (_, fhtml) = material_html(flow, opts, false);
            q.insert("question_text".into(), json!(fhtml));
        }
    }

    // Points from resprocessing setvar / decvar maxvalue if not in metadata
    let resproc = find_descendant(item, "resprocessing");
    if !q.contains_key("points_possible") {
        if let Some(rp) = resproc {
            let max_set: Option<i64> = rp
                .descendants()
                .filter(|n| {
                    n.tag_name().name() == "setvar"
                        && n.attribute("varname")
                            .is_some_and(|v| v.eq_ignore_ascii_case("que_score"))
                        && n.attribute("action") == Some("Set")
                })
                .map(|n| ruby_to_i(&collect_text(n)))
                .max();
            let add_max: Option<i64> = if max_set.is_none()
                && pres.is_some_and(|p| find_descendant(p, "response_lid").is_some())
            {
                rp.descendants()
                    .find(|n| {
                        n.tag_name().name() == "decvar"
                            && n.attribute("varname")
                                .is_some_and(|v| v.eq_ignore_ascii_case("que_score"))
                    })
                    .and_then(|n| n.attribute("maxvalue"))
                    .map(ruby_to_i)
            } else {
                None
            };
            if let Some(m) = max_set.or(add_max) {
                if m > 0 {
                    q.insert("points_possible".into(), json!(m));
                }
            }
        }
    }

    let mut next_id = |resp_id: Option<&str>| -> u32 {
        if opts.flavor.as_deref() == Some("canvas") {
            let s = if has_orig && !orig_ids.is_empty() {
                orig_ids.remove(0)
            } else {
                resp_id
                    .unwrap_or_default()
                    .trim_start_matches("response_")
                    .to_string()
            };
            let n = ruby_to_i(&s);
            if n != 0 && !s.chars().any(|c| c.is_ascii_alphabetic()) {
                return n as u32;
            }
        }
        answer_id(used_ids).unwrap_or(1)
    };

    if matches!(meta_qtype, Some("text_only_question" | "file_upload_question")) {
        q.insert("question_type".into(), json!(meta_qtype.unwrap()));
    } else if meta_qtype == Some("matching_question") {
        q.insert("question_type".into(), json!("matching_question"));
        let mut matches = Vec::new();
        let mut match_map: HashMap<String, i64> = HashMap::new();
        let mut answers = Vec::new();
        let mut ans_map: HashMap<String, usize> = HashMap::new();
        if let Some(p) = pres {
            let lids: Vec<_> = p
                .descendants()
                .filter(|n| n.tag_name().name() == "response_lid")
                .collect();
            if let Some(&first_lid) = lids.first() {
                for rl in first_lid
                    .descendants()
                    .filter(|n| n.tag_name().name() == "response_label")
                {
                    let ident = rl.attribute("ident").unwrap_or_default();
                    let digits: String = ident
                        .chars()
                        .skip_while(|c| !c.is_ascii_digit())
                        .take_while(|c| c.is_ascii_digit())
                        .collect();
                    let mid_n = digits
                        .parse::<i64>()
                        .unwrap_or_else(|_| next_id(None) as i64);
                    let (plain, _) = material_html(rl, opts, true);
                    match_map.insert(ident.to_string(), mid_n);
                    matches.push(json!({"match_id": mid_n, "text": plain}));
                }
            }
            for lid in lids {
                let rid = lid.attribute("ident").unwrap_or_default();
                let (plain, html) = material_html(lid, opts, true);
                let aid = next_id(Some(rid));
                let mut ans = Map::new();
                ans.insert("id".into(), json!(aid));
                ans.insert("text".into(), json!(plain));
                ans.insert("left".into(), json!(plain));
                if html.contains('<') {
                    ans.insert("html".into(), json!(html));
                    ans.insert("left_html".into(), json!(html));
                }
                let idx = answers.len();
                ans_map.insert(rid.to_string(), idx);
                answers.push(ans);
            }
        }
        if let Some(rp) = resproc {
            for rc in rp.descendants().filter(|n| n.tag_name().name() == "respcondition") {
                let has_add = rc.descendants().any(|n| {
                    n.tag_name().name() == "setvar"
                        && n.attribute("action").is_some_and(|a| a.eq_ignore_ascii_case("Add"))
                });
                if has_add {
                    if let Some(ve) = find_descendant(rc, "varequal") {
                        let rid = ve.attribute("respident").unwrap_or_default();
                        let val = collect_text(ve).trim().to_string();
                        if let (Some(&idx), Some(&mid_n)) = (ans_map.get(rid), match_map.get(&val)) {
                            answers[idx].insert("match_id".into(), json!(mid_n));
                            if let Some(m) = matches.iter().find(|m| m["match_id"].as_i64() == Some(mid_n)) {
                                if let Some(rt) = m["text"].as_str() {
                                    answers[idx].insert("right".into(), json!(unescape_html_entities(rt)));
                                }
                            }
                        }
                    }
                }
            }
        }
        q.insert("matches".into(), Value::Array(matches));
        q.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
    } else if meta_qtype == Some("numerical_question") {
        q.insert("question_type".into(), json!("numerical_question"));
        let mut answers = Vec::new();
        if let Some(rp) = resproc {
            for rc in rp.descendants().filter(|n| n.tag_name().name() == "respcondition") {
                if let Some(or_n) = find_descendant(rc, "or") {
                    if let Some(ve) = find_descendant(or_n, "varequal") {
                        let exact_s = collect_text(ve).trim().to_string();
                        let exact_f = ruby_to_f(&exact_s);
                        let mut ans = Map::new();
                        ans.insert("weight".into(), json!(100));
                        ans.insert("text".into(), json!("answer_text"));
                        ans.insert("id".into(), json!(next_id(None)));
                        ans.insert("numerical_answer_type".into(), json!("exact_answer"));
                        ans.insert("exact".into(), json!(exact_f));
                        if let Some(ul) = find_descendant(or_n, "varlte") {
                            let margin = ruby_to_f(&collect_text(ul)) - exact_f;
                            ans.insert("margin".into(), json!(margin));
                        }
                        answers.push(Value::Object(ans));
                    }
                } else if let Some(and_n) = find_descendant(rc, "and") {
                    let lo = find_descendant(and_n, "vargte");
                    let hi = find_descendant(and_n, "varlte");
                    if lo.is_some() || hi.is_some() {
                        let mut ans = Map::new();
                        ans.insert("weight".into(), json!(100));
                        ans.insert("text".into(), json!("answer_text"));
                        ans.insert("id".into(), json!(next_id(None)));
                        ans.insert("numerical_answer_type".into(), json!("range_answer"));
                        if let Some(l) = lo {
                            ans.insert("start".into(), json!(ruby_to_f(&collect_text(l))));
                        }
                        if let Some(h) = hi {
                            ans.insert("end".into(), json!(ruby_to_f(&collect_text(h))));
                        }
                        answers.push(Value::Object(ans));
                    }
                }
            }
        }
        q.insert("answers".into(), Value::Array(answers));
    } else if meta_qtype == Some("calculated_question") {
        q.insert("question_type".into(), json!("calculated_question"));
        let mut vars = Vec::new();
        let mut answers = Vec::new();
        let mut formulas = Vec::new();
        if let Some(calc) = find_descendant(item, "calculated") {
            if let Some(tol) = find_descendant(calc, "answer_tolerance") {
                let t = collect_text(tol);
                if !t.chars().any(|c| !c.is_ascii_digit() && c != '.') {
                    q.insert("answer_tolerance".into(), json!(ruby_to_f(&t)));
                } else {
                    q.insert("answer_tolerance".into(), json!(t));
                }
            }
            if let Some(fnodes) = find_descendant(calc, "formulas") {
                q.insert(
                    "formula_decimal_places".into(),
                    json!(fnodes.attribute("decimal_places").map(ruby_to_i).unwrap_or(0)),
                );
                for f in fnodes.descendants().filter(|n| n.tag_name().name() == "formula") {
                    formulas.push(json!({"formula": collect_text(f)}));
                }
            }
            if let Some(vnode) = find_descendant(calc, "vars") {
                for v in vnode.descendants().filter(|n| n.tag_name().name() == "var") {
                    let mut vo = Map::new();
                    vo.insert("name".into(), v.attribute("name").map(|s| json!(s)).unwrap_or(Value::Null));
                    vo.insert("scale".into(), json!(v.attribute("scale").map(ruby_to_i).unwrap_or(0)));
                    if let Some(mn) = find_descendant(v, "min") {
                        vo.insert("min".into(), json!(ruby_to_f(&collect_text(mn))));
                    }
                    if let Some(mx) = find_descendant(v, "max") {
                        vo.insert("max".into(), json!(ruby_to_f(&collect_text(mx))));
                    }
                    vars.push(Value::Object(vo));
                }
            }
            if let Some(vsnode) = find_descendant(calc, "var_sets") {
                for vs in vsnode.descendants().filter(|n| n.tag_name().name() == "var_set") {
                    let mut set = Map::new();
                    set.insert("weight".into(), json!(100));
                    let id_v = vs
                        .attribute("ident")
                        .filter(|s| !s.is_empty())
                        .map(|s| json!(s))
                        .unwrap_or_else(|| json!(answer_id(used_ids).unwrap_or(1)));
                    set.insert("id".into(), id_v);
                    if let Some(a) = find_descendant(vs, "answer") {
                        set.insert("answer".into(), json!(ruby_to_f(&collect_text(a))));
                    }
                    let mut svs = Vec::new();
                    for v in vs.descendants().filter(|n| n.tag_name().name() == "var") {
                        svs.push(json!({"name": v.attribute("name"), "value": ruby_to_f(&collect_text(v))}));
                    }
                    set.insert("variables".into(), Value::Array(svs));
                    answers.push(Value::Object(set));
                }
            }
        }
        q.insert("variables".into(), Value::Array(vars));
        q.insert("formulas".into(), Value::Array(formulas));
        q.insert("answers".into(), Value::Array(answers));
    } else if matches!(
        meta_qtype,
        Some("fill_in_multiple_blanks_question" | "multiple_dropdowns_question")
    ) {
        let qtype = meta_qtype.unwrap();
        q.insert("question_type".into(), json!(qtype));
        let mut answers = Vec::new();
        let mut idx_map: HashMap<String, usize> = HashMap::new();
        if let Some(p) = pres {
            for lid in p.descendants().filter(|n| n.tag_name().name() == "response_lid") {
                let bid = lid
                    .attribute("ident")
                    .unwrap_or_default()
                    .trim_start_matches("response_")
                    .to_string();
                for rl in lid.descendants().filter(|n| n.tag_name().name() == "response_label") {
                    let cid = rl.attribute("ident").unwrap_or_default();
                    let (plain, _) = material_html(rl, opts, true);
                    let mut ans = Map::new();
                    ans.insert("id".into(), json!(next_id(Some(cid))));
                    ans.insert(
                        "weight".into(),
                        json!(if qtype == "multiple_dropdowns_question" { 0 } else { 100 }),
                    );
                    ans.insert("text".into(), json!(plain));
                    ans.insert("blank_id".into(), json!(bid));
                    let idx = answers.len();
                    idx_map.insert(cid.to_string(), idx);
                    answers.push(ans);
                }
            }
        }
        if qtype == "multiple_dropdowns_question" {
            if let Some(rp) = resproc {
                for rc in rp.descendants().filter(|n| n.tag_name().name() == "respcondition") {
                    let has_add = rc.descendants().any(|n| {
                        n.tag_name().name() == "setvar"
                            && n.attribute("action").is_some_and(|a| a.eq_ignore_ascii_case("Add"))
                    });
                    if has_add {
                        if let Some(ve) = find_descendant(rc, "varequal") {
                            if let Some(&idx) = idx_map.get(collect_text(ve).trim()) {
                                answers[idx].insert("weight".into(), json!(100));
                            }
                        }
                    }
                }
            }
        }
        q.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
    } else if pres.is_some_and(|p| find_descendant(p, "response_lid").is_some()) {
        // Choice / multiple answers / true-false
        let mut answers: Vec<Map<String, Value>> = Vec::new();
        let mut idx_map: HashMap<String, usize> = HashMap::new();
        if let Some(p) = pres {
            for rl in p.descendants().filter(|n| n.tag_name().name() == "response_label") {
                let cid = rl.attribute("ident").unwrap_or_default().to_string();
                let (plain, html) = material_html(rl, opts, true);
                let mut ans = Map::new();
                ans.insert("weight".into(), json!(0));
                ans.insert("migration_id".into(), json!(cid));
                ans.insert("id".into(), json!(next_id(Some(&cid))));
                ans.insert(
                    "text".into(),
                    json!(if plain.is_empty() { "No answer text provided." } else { &plain }),
                );
                let escaped_plain = canvas_web_core::redirect::html_escape(&plain);
                if !html.is_empty() && html != escaped_plain {
                    ans.insert("html".into(), json!(html));
                }
                let idx = answers.len();
                idx_map.insert(cid, idx);
                answers.push(ans);
            }
        }
        if let Some(rp) = resproc {
            for rc in rp.descendants().filter(|n| n.tag_name().name() == "respcondition") {
                let score_pos = rc.descendants().any(|n| {
                    n.tag_name().name() == "setvar" && ruby_to_f(&collect_text(n)) > 0.0
                });
                let fb_ref = find_descendant(rc, "displayfeedback")
                    .and_then(|d| d.attribute("linkrefid"))
                    .map(str::to_string);
                if let Some(cv) = find_descendant(rc, "conditionvar") {
                    // Collect positive varequals (not inside <not>)
                    let mut pos_ids = Vec::new();
                    collect_positive_varequals(cv, &mut pos_ids);
                    for pid in pos_ids {
                        if let Some(&idx) = idx_map.get(&pid) {
                            if score_pos {
                                answers[idx].insert("weight".into(), json!(100));
                            }
                            if let Some(ref fref) = fb_ref {
                                let low = fref.to_ascii_lowercase();
                                if !low.contains("correct")
                                    && !low.contains("wrong")
                                    && !low.contains("general")
                                {
                                    if let Some((ft, fh)) = feedbacks.get(fref) {
                                        answers[idx].insert("comments".into(), json!(ft));
                                        if let Some(h) = fh {
                                            answers[idx].insert("comments_html".into(), json!(h));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let correct_count = answers
            .iter()
            .filter(|a| a.get("weight").and_then(Value::as_i64).unwrap_or(0) > 0)
            .count();
        let mut qtype = if let Some(mt) = meta_qtype {
            mt
        } else if correct_count == 1 {
            "multiple_choice_question"
        } else {
            "multiple_answers_question"
        };
        if qtype == "true_false_question" {
            let has_true = answers.iter().any(|a| {
                a.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.to_ascii_lowercase().contains("true"))
            });
            let has_false = answers.iter().any(|a| {
                a.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.to_ascii_lowercase().contains("false"))
            });
            if !(answers.len() == 2 && has_true && has_false) {
                qtype = "multiple_choice_question";
            }
        }
        q.insert("question_type".into(), json!(qtype));
        q.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
    } else {
        // Short answer or essay (response_str / render_fib)
        let mut answers = Vec::new();
        if let Some(rp) = resproc {
            for rc in rp.descendants().filter(|n| n.tag_name().name() == "respcondition") {
                for ve in rc.descendants().filter(|n| n.tag_name().name() == "varequal") {
                    let txt = collect_text(ve);
                    if txt.is_empty() {
                        continue;
                    }
                    let mut ans = Map::new();
                    ans.insert("id".into(), json!(next_id(None)));
                    ans.insert("weight".into(), json!(100));
                    ans.insert("text".into(), json!(txt));
                    ans.insert("comments".into(), json!(""));
                    answers.push(Value::Object(ans));
                }
            }
        }
        let qtype = match meta_qtype {
            Some("embedded_answers_question") => "essay_question",
            Some("short_answer_question") if answers.is_empty() => "essay_question",
            Some(mt) => mt,
            None if !answers.is_empty() => "short_answer_question",
            None => "essay_question",
        };
        q.insert("question_type".into(), json!(qtype));
        q.insert("answers".into(), Value::Array(answers));
    }

    // Attach item-level feedback
    for (fid, (ft, fh)) in &feedbacks {
        let low = fid.to_ascii_lowercase();
        if low.contains("wrong") || low.contains("incorrect") || low.ends_with("_ic") {
            q.insert("incorrect_comments".into(), json!(ft));
            if let Some(h) = fh {
                q.insert("incorrect_comments_html".into(), json!(h));
            }
        } else if low.contains("correct") || low.ends_with("_c") {
            q.insert("correct_comments".into(), json!(ft));
            if let Some(h) = fh {
                q.insert("correct_comments_html".into(), json!(h));
            }
        } else if low.contains("general") || low.contains("_all") {
            q.insert("neutral_comments".into(), json!(ft));
            if let Some(h) = fh {
                q.insert("neutral_comments_html".into(), json!(h));
            }
        }
    }

    q.entry("points_possible".to_string())
        .or_insert_with(|| json!(1));
    Value::Object(q)
}

fn collect_positive_varequals(node: Node<'_, '_>, out: &mut Vec<String>) {
    for ch in node.children().filter(Node::is_element) {
        match ch.tag_name().name() {
            "not" => {}
            "varequal" => out.push(collect_text(ch).trim().to_string()),
            _ => collect_positive_varequals(ch, out),
        }
    }
}
