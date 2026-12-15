//! The part of `routes::assignments::pages` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/pages.rs.

use std::sync::OnceLock;
use base64::Engine as _;
use canvas_db::assignments_store as store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::{Unported, View};
use chrono::{Datelike, NaiveDateTime};
use minijinja::{Environment, context};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;
pub mod tool_page;

use super::jwt_encryption_key;
use crate::api::Fallback;
use crate::page::env_helpers::{ConditionalReleaseOpts, ContextActionSource, insert_context_action_source, insert_tutorial_js_env, insert_conditional_release_js_env};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page;
use crate::page::{CourseShell, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

pub fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // Match Rails ERB::Util.html_escape: escape & < > " ' (as &#39;), never `/`
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                let s = value.to_string();
                let mut escaped = String::with_capacity(s.len());
                for ch in s.chars() {
                    match ch {
                        '&' => escaped.push_str("&amp;"),
                        '<' => escaped.push_str("&lt;"),
                        '>' => escaped.push_str("&gt;"),
                        '"' => escaped.push_str("&quot;"),
                        '\'' => escaped.push_str("&#39;"),
                        _ => escaped.push(ch),
                    }
                }
                out.write_str(&escaped)?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_function("t", crate::page::layout::template_t);
        e.add_function("label", crate::page::layout::template_label);
        e.add_function("t_html", crate::page::layout::template_t_html);
        e.add_template("edit.html", include_str!("../../../../web/templates/assignments/edit.html"))
            .expect("edit.html template");
        e.add_template(
            "show_teacher.html",
            include_str!("../../../../web/templates/assignments/show_teacher.html"),
        )
        .expect("show_teacher.html template");
        e.add_template(
            "submit_assignment.html",
            include_str!("../../../../web/templates/assignments/submit_assignment.html"),
        )
        .expect("submit_assignment.html template");
        e.add_template(
            "student_overview.html",
            include_str!("../../../../web/templates/assignments/student_overview.html"),
        )
        .expect("student_overview.html template");
        e.add_template(
            "show_student.html",
            include_str!("../../../../web/templates/assignments/show_student.html"),
        )
        .expect("show_student.html template");
        e.add_template(
            "submission_sidebar.html",
            include_str!("../../../../web/templates/assignments/submission_sidebar.html"),
        )
        .expect("submission_sidebar.html template");
        e.add_template(
            "show_sidebar.html",
            include_str!("../../../../web/templates/assignments/show_sidebar.html"),
        )
        .expect("show_sidebar.html template");
        e.add_template("syllabus.html", include_str!("../../../../web/templates/assignments/syllabus.html"))
            .expect("syllabus.html template");
        e.add_template(
            "syllabus_right_side.html",
            include_str!("../../../../web/templates/assignments/syllabus_right_side.html"),
        )
        .expect("syllabus_right_side.html template");
        e.add_template(
            "rubrics_component.html",
            include_str!("../../../../web/templates/assignments/rubrics_component.html"),
        )
        .expect("rubrics_component.html template");
        e.add_template(
            "rubric_full.html",
            include_str!("../../../../web/templates/assignments/rubric_full.html"),
        )
        .expect("rubric_full.html template");
        e.add_template(
            "assignment_rubric_dialog.html",
            include_str!("../../../../web/templates/assignments/assignment_rubric_dialog.html"),
        )
        .expect("assignment_rubric_dialog.html template");
        e.add_template(
            "rubric_dialog.html",
            include_str!("../../../../web/templates/assignments/rubric_dialog.html"),
        )
        .expect("rubric_dialog.html template");
        e.add_template(
            "rubric_criterion_dialog.html",
            include_str!("../../../../web/templates/assignments/rubric_criterion_dialog.html"),
        )
        .expect("rubric_criterion_dialog.html template");
        e.add_template(
            "rubric_empty.html",
            include_str!("../../../../web/templates/assignments/rubric_empty.html"),
        )
        .expect("rubric_empty.html template");
        e.add_template(
            "peer_reviews.html",
            include_str!("../../../../web/templates/assignments/peer_reviews.html"),
        )
        .expect("peer_reviews.html template");
        e.add_template(
            "peer_review_assignment.html",
            include_str!("../../../../web/templates/assignments/peer_review_assignment.html"),
        )
        .expect("peer_review_assignment.html template");
        e.add_template(
            "peer_reviews_sidebar.html",
            include_str!("../../../../web/templates/assignments/peer_reviews_sidebar.html"),
        )
        .expect("peer_reviews_sidebar.html template");
        e
    })
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub fn flag_env<'a>(req: &'a Req, shell: &Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

pub async fn assignment_perm(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    assignment_id: i64,
    right: &str,
) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let fenv = flag_env(req, shell);
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(
        pool,
        &mut facts,
        &CourseworkScope {
            assignments: vec![assignment_id],
            ..Default::default()
        },
    )
    .await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let granted = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .coursework
                .assignments
                .get(&assignment_id)
                .is_some_and(|a| p.grants(a, Some(UserId(me)), right))
        })
        .await?;
    Ok(granted)
}

/// Assignment#read and the overridden lock NewQuizzesController checks
/// before a student starts or resumes an attempt.
pub async fn native_assignment_allowed(
    req: &Req, shell: &Shell, course_id: i64, assignment_id: i64, taking: bool,
) -> Result<bool, Fallback> {
    if !assignment_perm(req, shell, course_id, assignment_id, "read").await? {
        return Ok(false);
    }
    if !taking {
        return Ok(true);
    }
    let pool = req.ctx.app.db.default_pool();
    let viewer = Some(shell.user.id);
    let now = req.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![assignment_id],
        viewer,
        ..Default::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, shell.root.id, now).await?;
    let (mut scope, coursework) = rows.policy_scopes(viewer, shell.root.id);
    scope.accounts.push(AccountId(shell.site_admin));
    let mut facts = load_groups(pool, &scope).await?;
    load_coursework(pool, &mut facts, &coursework).await?;
    let encryption_key = page_encryption_key(req)?;
    let jwt_key = jwt_encryption_key()?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    loop {
        let lock = flags.settle(&flag_env(req, shell), |features| {
            let p = Policy::new(&facts, features, now);
            let view = View { p: &p, rows: &rows.base, viewer, domain_root: shell.root.id, origin: &shell.base_url };
            let av = AssignmentView { view: &view, rows: &rows, encryption_key, jwt_key };
            let Some(row) = rows.assignments.get(&assignment_id) else { return Ok(false) };
            av.assignment_lock_info_unchecked(row).map(|l| l.is_none())
        }).await?;
        match lock {
            Err(Unported(crate::routes::modules::progression::GATED_LOCK)) if rows.module_tag_locks.is_none() => {
                rows.module_tag_locks = Some(crate::routes::modules::progression::assignment_gated_locks(
                    &req.ctx, course_id, shell.user.id, &rows, assignment_id,
                ).await?);
            }
            result => return Ok(result?),
        }
    }
}

pub async fn native_return_url(
    req: &Req, shell: &Shell, course_id: i64, referer: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let env = flag_env(req, shell);
    let target = Target::load(&env, ContextRef::Account(shell.root.id)).await?.ok_or(Fallback::NOT_FOUND)?;
    tool_page::quiz_return_url(shell, &env, &target, course_id, referer).await
}

/// `conditional_release_js_env(@assignment, includes: :rule)` on `#show`:
/// `assignment` (when unlocked for the viewer), `course_id`, `stats_url`, and
/// `rule`, the active rule `rule_triggered_by` finds for this assignment.
#[allow(clippy::too_many_arguments)]
pub async fn insert_show_conditional_release_env(
    env: &mut Map<String, Value>,
    pool: &canvas_db::PgPool,
    course_env: &penv::CourseEnvRow,
    account_chain: &[penv::AccountSettingRow],
    account_ids: &[i64],
    course_grading_standard_id: Option<i64>,
    a_row: &adb::Assignment,
    asg_id: i64,
    unlocked: bool,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    insert_conditional_release_js_env(
        env,
        pool,
        course_env,
        account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: Some(now),
            can_read_or_manage_assignments: true,
        },
    )
    .await?;
    let Some(Value::Object(mut cyoe)) = env.remove("CONDITIONAL_RELEASE_ENV") else {
        return Ok(false);
    };
    let rules = cyoe.shift_remove("active_rules");
    let rule = rules
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|rs| {
            rs.iter().find(|r| {
                let t = r.get("trigger_assignment_id");
                t.and_then(Value::as_i64) == Some(asg_id)
                    || t.and_then(Value::as_str) == Some(asg_id.to_string().as_str())
            })
        })
        .cloned()
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    if unlocked {
        let scheme = assignment_grading_scheme_map(
            pool,
            course_env.id,
            course_grading_standard_id,
            a_row.grading_standard_id,
            account_ids,
            now,
        )
        .await?;
        m.insert("assignment".into(), cr_assignment_attributes(asg_id, a_row, scheme));
    }
    m.extend(cyoe);
    let triggers = !rule.is_null();
    m.insert("rule".into(), rule);
    env.insert("CONDITIONAL_RELEASE_ENV".into(), Value::Object(m));
    Ok(triggers)
}

/// `ConditionalRelease::Service.assignment_attributes`, for callers that already
/// ruled out a non-default grading standard.
pub fn cr_assignment_attributes(id: i64, a: &adb::Assignment, grading_scheme: Map<String, Value>) -> Value {
    json!({
        "id": id,
        "title": a.title,
        "description": a.description,
        "points_possible": a.points_possible,
        "grading_type": a.grading_type,
        "submission_types": a.submission_types,
        "grading_scheme": Value::Object(grading_scheme),
    })
}

/// `will_paginate` with `WillPaginateHelper::AccessibleLinkRenderer`.
/// The view supplies its style and the escaped URL for each page.
pub fn will_paginate(current: i64, total: i64, bottom_margin: bool, href: impl Fn(i64) -> String) -> String {
    if total <= 1 {
        return String::new();
    }
    let (inner, outer) = (4i64, 1i64);
    let (mut from, mut to) = (current - inner, current + inner);
    if to > total {
        from -= to - total;
        to = total;
    }
    if from < 1 {
        to += 1 - from;
        from = 1;
        to = to.min(total);
    }
    let mut pages: Vec<Option<i64>> = Vec::new();
    if outer + 3 < from {
        pages.extend((1..=outer + 1).map(Some));
        pages.push(None);
    } else {
        pages.extend((1..from).map(Some));
    }
    pages.extend((from..=to).map(Some));
    if total - outer - 2 > to {
        pages.push(None);
        pages.extend((total - outer..=total).map(Some));
    } else {
        pages.extend((to + 1..=total).map(Some));
    }
    // `rel_value`: "prev"/"next", plus "start" for page 1
    let rel = |p: i64| match (p == current - 1, p == current + 1, p == 1) {
        (true, _, true) => " rel=\"prev start\"",
        (true, _, false) => " rel=\"prev\"",
        (_, true, true) => " rel=\"next start\"",
        (_, true, false) => " rel=\"next\"",
        (_, _, true) => " rel=\"start\"",
        _ => "",
    };
    let mut parts = Vec::new();
    if current > 1 {
        parts.push(format!(
            "<a class=\"previous_page\" aria-label=\"Previous Page\"{} href=\"{}\">&#8592; Previous</a>",
            rel(current - 1),
            href(current - 1)
        ));
    } else {
        parts.push("<span class=\"previous_page disabled\" aria-label=\"Previous Page\">&#8592; Previous</span>".into());
    }
    for p in pages {
        parts.push(match p {
            None => "<span class=\"gap\">&hellip;</span>".into(),
            Some(p) if p == current => format!("<em class=\"current\" aria-label=\"Page {p}\">{p}</em>"),
            Some(p) => format!("<a{} aria-label=\"Page {p}\" href=\"{}\">{p}</a>", rel(p), href(p)),
        });
    }
    if current < total {
        parts.push(format!(
            "<a class=\"next_page\" aria-label=\"Next Page\" rel=\"next\" href=\"{}\">Next &#8594;</a>",
            href(current + 1)
        ));
    } else {
        parts.push("<span class=\"next_page disabled\" aria-label=\"Next Page\">Next &#8594;</span>".into());
    }
    let style = if bottom_margin {
        " style=\"margin-bottom: 1em;\""
    } else {
        ""
    };
    format!(
        "<div role=\"navigation\" aria-label=\"Pagination\" class=\"pagination\"{style}>{}</div>",
        parts.join(" ")
    )
}

pub fn course_inherited_string(
    course_settings: Option<&str>,
    account_chain: &[penv::AccountSettingRow],
    key: &str,
) -> Option<String> {
    let mut acc_val: Option<String> = None;
    for acc in account_chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .is_some_and(|l| matches!(l, Yaml::Boolean(true)));
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::String(s)) => Some(s.clone()),
            _ => None,
        };
        if locked {
            return parsed;
        }
        if parsed.is_some() {
            acc_val = parsed;
        }
    }
    let cs = Settings::parse(course_settings);
    match cs.get(key) {
        Some(Yaml::String(s)) => Some(s.clone()),
        _ => acc_val,
    }
}

pub fn default_grading_scheme_json() -> Value {
    Value::Array(
        DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(label, bound)| json!([label, bound]))
            .collect(),
    )
}

/// `GradingStandard.upgrade_data(data, version)` + `data=` rounding to 4 decimals.
pub fn upgrade_scheme_data(
    mut data: Vec<(String, SchemeBound)>,
    version: i32,
) -> Result<Vec<(String, SchemeBound)>, String> {
    match version {
        2 => Ok(data),
        1 => {
            if !data.is_empty() {
                for i in 0..data.len() - 1 {
                    let next_val = match data[i + 1].1 {
                        SchemeBound::Float(f) => f,
                        SchemeBound::Int(n) => n as f64,
                    };
                    let v = ((next_val + 0.01) * 10_000.0).round() / 10_000.0;
                    data[i].1 = SchemeBound::Float(v);
                }
                if let Some(last) = data.last_mut() {
                    last.1 = SchemeBound::Int(0);
                }
            }
            Ok(data)
        }
        _ => Err(format!("Unknown GradingStandard data version: {version}")),
    }
}

pub fn scheme_bound_json(b: SchemeBound) -> Value {
    match b {
        SchemeBound::Float(f) => json!(f),
        SchemeBound::Int(n) => json!(n),
    }
}

/// Resolve `Course#grading_standard_or_default` (`grading_scheme`, `points_based`, `scaling_factor`).
pub async fn course_grading_standard_env(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_gs_id: Option<i64>,
    account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(Value, bool, f64), Fallback> {
    let gs_id = if let Some(id) = course_gs_id.filter(|&i| i > 0) {
        Some(id)
    } else {
        let concluded = canvas_db::submissions_grading::load_grading_course(pool, course_id)
            .await?
            .is_some_and(|c| c.is_concluded(now));
        if concluded {
            None
        } else {
            let nearest_first: Vec<i64> = account_ids.iter().rev().copied().collect();
            store::account_chain_default_grading_standard_id(pool, &nearest_first).await?
        }
    };
    if let Some(id) = gs_id {
        if let Some(row) = store::grading_standard_env_by_id(pool, id).await? {
            if let Some(raw) = scheme_data(row.data.as_deref()) {
                let data = upgrade_scheme_data(raw, row.version.unwrap_or(1))
                    .map_err(|message| Fallback::raised("RuntimeError", message))?;
                let arr = Value::Array(
                    data.into_iter()
                        .map(|(n, b)| json!([n, scheme_bound_json(b)]))
                        .collect(),
                );
                return Ok((arr, row.points_based, row.scaling_factor));
            }
        }
    }
    Ok((default_grading_scheme_json(), false, 1.0))
}

pub async fn assignment_grading_scheme_map(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_gs_id: Option<i64>,
    asg_gs_id: Option<i64>,
    account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<Map<String, Value>, Fallback> {
    if let Some(id) = asg_gs_id.filter(|&i| i > 0) {
        if let Some(row) = store::grading_standard_env_by_id(pool, id).await? {
            if let Some(raw) = scheme_data(row.data.as_deref()) {
                let data = upgrade_scheme_data(raw, row.version.unwrap_or(1))
                    .map_err(|message| Fallback::raised("RuntimeError", message))?;
                return Ok(data
                    .into_iter()
                    .map(|(n, b)| (n, scheme_bound_json(b)))
                    .collect());
            }
        }
    }
    let (arr, _, _) =
        course_grading_standard_env(pool, course_id, course_gs_id, account_ids, now).await?;
    let mut map = Map::new();
    if let Value::Array(items) = arr {
        for item in items {
            if let Value::Array(mut pair) = item {
                if pair.len() == 2 {
                    let v = pair.pop().unwrap();
                    if let Some(k) = pair.pop().and_then(|x| x.as_str().map(str::to_string)) {
                        map.insert(k, v);
                    }
                }
            }
        }
    }
    Ok(map)
}

/// A `grading_standards.data` bound: Ruby Floats and Integers print differently
/// through `I18n.n` ("94.0" vs "0").
#[derive(Clone, Copy)]
pub enum SchemeBound {
    Float(f64),
    Int(i64),
}

/// `grading_standards.data` when every bound is a YAML Float or Integer in 0..=1
/// (a BigDecimal would print through `I18n.n` differently again).
pub fn scheme_data(raw: Option<&str>) -> Option<Vec<(String, SchemeBound)>> {
    let val = canvas_core::yaml::decode(raw?).ok()?;
    val.as_array()?
        .iter()
        .map(|row| match row.as_array()? {
            [name, canvas_core::yaml::Value::Float(f)] if f.is_finite() && (0.0..=1.0).contains(f) => {
                Some((name.as_str()?.to_string(), SchemeBound::Float(*f)))
            }
            [name, canvas_core::yaml::Value::Int(n)] if (0..=1).contains(n) => {
                Some((name.as_str()?.to_string(), SchemeBound::Int(*n)))
            }
            _ => None,
        })
        .collect()
}

pub fn page_encryption_key(req: &Req) -> Result<&str, Fallback> {
    Ok(req.ctx.app.encryption_keys.current())
}

/// `Array#to_sentence` (`:or` for Canvas' `ToSentenceWithSimpleOr`)
pub fn to_sentence(l: &str, parts: &[&str], or: bool) -> Option<String> {
    let conn = |name: &str, default: &str| {
        let key = if or && name != "words_connector" { format!("support.array.or.{name}") } else { format!("support.array.{name}") };
        crate::i18n::t(l, &key, default, &[])
    };
    match parts.len() {
        0 => None,
        1 => Some(parts[0].to_string()),
        2 => Some(format!("{}{}{}", parts[0], conn("two_words_connector", if or { " or " } else { " and " }), parts[1])),
        n => Some(format!(
            "{}{}{}",
            parts[..n - 1].join(&conn("words_connector", ", ")),
            conn("last_word_connector", if or { ", or " } else { ", and " }),
            parts[n - 1]
        )),
    }
}

/// `AssignmentsHelper#i18n_grade`: `I18n.n(round_if_whole(number), percentage:)`.
pub fn format_i18n_grade_in(l: &str, grade: &str, grading_type: Option<&str>) -> String {
    let gt = grading_type.unwrap_or("");
    if gt == "pass_fail" {
        if grade == "complete" {
            return crate::i18n::t_inferred(l, "Complete", &[]);
        } else if grade == "incomplete" {
            return crate::i18n::t_inferred(l, "Incomplete", &[]);
        }
    }
    let trimmed = grade.strip_suffix('%').unwrap_or(grade);
    if let Ok(num) = trimmed.parse::<f64>() {
        let eff_gt = if gt.is_empty() {
            if grade.ends_with('%') { "percent" } else { "points" }
        } else {
            gt
        };
        if eff_gt == "points" || eff_gt == "percent" {
            let s = if (num - num.round()).abs() < 1e-9 {
                format!("{}", num.round() as i64)
            } else {
                format!("{num}")
            };
            if l == "en" {
                return if eff_gt == "percent" { format!("{s}%") } else { s };
            }
            let sep = crate::i18n::t(l, "number.format.separator", ".", &[]);
            return if eff_gt == "percent" {
                // `number_to_percentage` (no delimiter)
                let n = s.replace('.', &sep);
                crate::i18n::lookup(l, "number.percentage.format.format")
                    .unwrap_or_else(|| "%n%".into())
                    .replace("%n", &n)
            } else {
                let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
                let int = int.parse::<i64>().map_or_else(|_| int.to_string(), |i| crate::i18n::delimited(l, i));
                frac.map_or(int.clone(), |f| format!("{int}{sep}{f}"))
            };
        }
    }
    if gt == "letter_grade" {
        return grade.replace('-', "\u{2212}");
    }
    grade.to_string()
}

/// `AbstractAssignment#score_to_grade(score, grade, force_letter_grade: true)`.
pub fn forced_letter_grade(
    score: Option<f64>,
    given_grade: Option<&str>,
    points_possible: Option<f64>,
    gs: &canvas_db::submissions_grading::GradingStandardData,
) -> Result<String, Fallback> {
    let result = match (points_possible.filter(|&p| p > 0.0), given_grade, score) {
        // `BigDecimal(score) / BigDecimal(points_possible) * 100`, then `.to_f`
        (Some(pp), _, _) => gs.score_to_grade((score.unwrap_or(0.0) / pp * 100.0 * 1e9).round() / 1e9),
        (None, Some(_), Some(s)) if s == 0.0 => "complete".to_string(),
        (None, Some(g), Some(s)) if s < 0.0 => gs.matching_scheme_key(g).unwrap_or_else(|| g.to_string()),
        (None, Some(_), Some(_)) => gs.score_to_grade(100.0),
        (None, Some(_), None) => return Err(Fallback::nil_method("<")),
        (None, None, s) => gs.score_to_grade(s.unwrap_or(0.0)),
    };
    // `round_if_whole(result).to_s`: a String stays as is
    Ok(result)
}

pub struct SyllabusView {
    pub env: Map<String, Value>,
    pub content: String,
    pub right_side: Option<String>,
    pub show_summary: bool,
}

/// Shared syllabus partials. On the course home page the course name is
/// the heading and CoursesController already provided the tutorial data.
pub async fn syllabus_view(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    course_id: i64,
    course: &store::SyllabusCourse,
    home_header: Option<&str>,
) -> Result<SyllabusView, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let zone = shell.zone()?;
    let can_read = ctx.can("read");
    let body = course.syllabus_body.as_deref();
    let summary = Settings::parse(course.settings.as_deref())
        .get("syllabus_course_summary")
        .map_or(true, |v| !matches!(v, Yaml::Boolean(false)) && !matches!(v, Yaml::String(s) if s == "false" || s == "0"));
    let weighted = course.group_weighting_scheme.as_deref() == Some("percent");
    // `weighted_grading_periods?` swaps the group weights for the periods'
    let weighted_periods = if summary {
        store::weighted_term_grading_periods(pool, course_id, course.enrollment_term_id).await?
    } else {
        None
    };
    let groups = if summary && weighted_periods.is_none() {
        let mut g = store::syllabus_assignment_groups(pool, course_id).await?;
        if weighted && g.windows(2).any(|w| w[0].0 == w[1].0) {
            // Rails orders ties by an ICU collation key on `name`.
            g.sort_by(|a, b| {
                a.0.cmp(&b.0).then_with(|| {
                    let ka = canvas_core::icu_collation::collation_key(a.1.as_deref().unwrap_or(""));
                    let kb = canvas_core::icu_collation::collation_key(b.1.as_deref().unwrap_or(""));
                    ka.cmp(&kb).then_with(|| a.1.cmp(&b.1))
                })
            });
        }
        g
    } else {
        vec![]
    };
    let fenv = flag_env(req, shell);
    let acct_target = Target::existing(&fenv, ContextRef::Account(course.account_id))
        .await?;
    let versioning = fenv.feature_enabled(&acct_target, "syllabus_versioning").await?;
    // `syllabus_user_content`: `user_content(body, user:, is_public:, location:)`
    let rendered_body: Option<String> = match body {
        Some(b) if !syllabus_body_is_plain(b) => {
            let root = Target::account(&fenv, course.root_account_id).await?;
            let location = format!("course_syllabus_{course_id}");
            let tagged = fenv.feature_enabled(&root, "disable_file_verifiers_in_public_syllabus").await?;
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: course_id,
                media_ctx: None,
                location: tagged.then_some(location.as_str()),
                viewer: (can_read && !shell.anonymous).then_some(shell.user.id),
                is_public: !can_read,
            };
            let ureq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
            Some(crate::user_content::rewrite_html(&ureq, b, &c).await?)
        }
        other => other.map(str::to_string),
    };
    let can_edit = ctx.can("manage_course_content_edit");
    let can_manage_content = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");

    // `rce_js_env` runs first in the action.
    let mut env = Map::new();
    let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: !shell.anonymous,
            context: RceContext::Course {
                account_id: course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled,
            },
            account_chain: None,
        },
    )
    .await?;
    if home_header.is_none() {
        insert_context_action_source(&mut env, ContextActionSource::Syllabus);
        insert_tutorial_js_env(&mut env, pool, &fenv, shell, true, ctx.can("manage")).await?;
        if summary {
            env.insert("SYLLABUS_PER_PAGE".into(), json!(100));
        }
    }
    env.insert("CAN_READ".into(), json!(can_read));
    env.insert("SYLLABUS_BODY".into(), json!(rendered_body.as_deref().unwrap_or("")));

    let today = zone.today(req.ctx.clock.now_naive());
    let locale = shell.locale.as_str();
    let offset = crate::i18n::lookup(locale, "dow_offset").and_then(|s| s.parse().ok()).unwrap_or(0);
    let weeks = mini_calendar_weeks(today, offset);
    let month_name = crate::i18n::lookup_seq(locale, "date.month_names")
        .and_then(|months| months.get(today.month() as usize).cloned().flatten())
        .unwrap_or_else(|| MONTH_NAMES[today.month0() as usize].into());
    let day_names = crate::i18n::lookup_seq(locale, "date.day_names")
        .unwrap_or_else(|| DAY_NAMES.iter().map(|s| Some(s.to_string())).collect());
    let year = today.year();
    let mut tally = 0.0;
    let groups_ctx: Vec<Value> = groups
        .iter()
        .map(|(_, name, w)| {
            tally += w.unwrap_or(0.0);
            json!({
                "name": name.clone().unwrap_or_else(|| "Group".into()),
                "weight_display": w.map_or_else(|| "none".to_string(), percentage),
            })
        })
        .collect();
    let k5 = ctx.elementary_enabled();
    let horizon = ctx.horizon_course();
    let show_summary = summary && !k5 && !horizon;
    let help_text_html = if horizon {
        String::new()
    } else if k5 {
        crate::redirect::html_escape(&crate::i18n::t_inferred(
            locale, "You can add important information here that you want to display under the Resources tab.", &[],
        ))
    } else {
        let help = crate::i18n::t(locale, "assignments.syllabus_content.instructions.syllabus",
            "The syllabus page shows a table-oriented view of the course schedule, and the basics of\ncourse grading.  You can add any other comments, notes, or thoughts you have about the course\nstructure, course policies or anything else.\n\nTo add some comments, click the \"Edit\" link at the top.", &[]);
        redcarpet::render_html(&crate::redirect::html_escape(&help), "")
    };
    let tpl = templates();
    let content = tpl
        .get_template("syllabus.html")
        .and_then(|t| {
            t.render(context! {
                locale,
                header_content => home_header.unwrap_or(if k5 { "Important Info" } else if horizon { "Overview" } else { "Course Syllabus" }),
                show_summary,
                can_edit,
                syllabus_versioning => versioning,
                course_id,
                syllabus_body_html => rendered_body.as_deref().unwrap_or(""),
                show_help_text => can_manage_content && body.is_none_or(|b| b.trim().is_empty()),
                help_text_html,
                csrf_input => syllabus_csrf_input(req),
                k5, horizon,
                show_summary_checkbox => !k5 && !horizon,
                syllabus_course_summary => summary,
            })
        })
        .map_err(|e| Fallback::template_error("syllabus", &e))?;
    let right_side = if k5 {
        None
    } else {
        Some(
            tpl.get_template("syllabus_right_side.html")
                .and_then(|t| {
                    t.render(context! {
                        syllabus_course_summary => summary,
                        locale,
                        mini_calendar => !horizon,
                        month_name,
                        year_number => year,
                        month_number => today.month(),
                        day_names,
                        weeks,
                        weighted,
                        weighted_periods => weighted_periods.as_ref().map(|ps| ps
                            .iter()
                            .map(|(title, w)| json!({
                                "title": title.clone().unwrap_or_else(|| "Grading Period".into()),
                                "weight_display": w.map_or_else(|| "none".to_string(), percentage),
                            }))
                            .collect::<Vec<_>>()),
                        groups => groups_ctx,
                        total_weight_display => percentage(tally),
                    })
                })
                .map_err(|e| Fallback::template_error("syllabus right side", &e))?,
        )
    };

    Ok(SyllabusView { env, content, right_side, show_summary })
}

pub const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];
pub const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// `user_content` reparses the body with Nokogiri; only bodies it leaves byte-identical are served.
pub fn syllabus_body_is_plain(b: &str) -> bool {
    let mut rest = b;
    if b.contains('&') {
        return false;
    }
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>') else { return false };
        let tag = &rest[i + 1..i + j];
        if !matches!(tag, "p" | "/p" | "strong" | "/strong" | "em" | "/em" | "br") {
            return false;
        }
        rest = &rest[i + j + 1..];
    }
    !rest.contains('>')
}

/// `I18n.n(x, percentage: true)`: precision 5, insignificant zeros stripped.
pub fn percentage(x: f64) -> String {
    let s = format!("{x:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

pub fn syllabus_csrf_input(req: &Req) -> String {
    if !req.ctx.csrf.protect {
        return String::new();
    }
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let tok = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    format!(
        "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
        crate::redirect::html_escape(&tok)
    )
}

/// `calendars/_mini_calendar.html.erb`'s six weeks, offset from the Sunday on or before the
/// last day of the previous month.
pub fn mini_calendar_weeks(today: chrono::NaiveDate, offset: i64) -> Vec<Vec<Value>> {
    let first = today.with_day(1).expect("day 1");
    let last_prev = first.pred_opt().expect("prev day");
    let mut day = last_prev - chrono::Duration::days(i64::from(last_prev.weekday().num_days_from_sunday()) - offset);
    let cur = first.month();
    let mut weeks = vec![];
    for _ in 0..6 {
        let mut week = vec![];
        for _ in 0..7 {
            let month_class = if day.month() == cur {
                "current_month".to_string()
            } else if day.month() == (cur + 1) % 12 {
                "other_month next_month".to_string()
            } else {
                "other_month previous_month".to_string()
            };
            let today_class = if day == today { " today" } else { "" };
            week.push(json!({
                "id": day.format("mini_day_%Y_%m_%d").to_string(),
                "class_attr": format!("mini_calendar_day day {month_class}{today_class} {}", day.format("date_%m_%d_%Y")),
                "sr_date": day.format("%e %B %Y").to_string(),
                "day": day.day(),
            }));
            day = day.succ_opt().expect("next day");
        }
        weeks.push(week);
    }
    weeks
}
