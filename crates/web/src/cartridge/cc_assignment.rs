//! `CC::AssignmentResources.create_canvas_assignment`: the canvas-specific
//! assignment block shared by assignments, graded topics and quizzes.
use super::bx::{Bx, rf};
use super::export::ExportSelection;
use canvas_core::yaml::RubyValue as R;
use canvas_jobs::worker::JobError;
use canvas_web_core::routes::migrations as settings;
use chrono::NaiveDateTime;
use sqlx::{PgPool, Row};

fn dt(v: Option<NaiveDateTime>) -> Option<String> {
    v.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
}

/// A serialized column decoded to JSON (`x.to_json`), `None` for nil.
fn yaml_json(raw: Option<&str>) -> Option<serde_json::Value> {
    let v = canvas_core::yaml::decode_ruby(raw?).ok()?;
    if matches!(v, R::Nil) {
        return None;
    }
    Some(super::importer::ruby_to_json(&v))
}

/// `ActiveSupport::JSON.encode`, which escapes `<`, `>` and `&`.
pub(super) fn to_json(v: &serde_json::Value) -> String {
    canvas_web_core::api::json::escape_html_entities(&v.to_string())
}

/// Writes the block at `level` (open elements around it) and returns it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_canvas_assignment(
    pool: &PgPool,
    aid: i64,
    level: usize,
    user_present: bool,
    selection: &ExportSelection,
    key: &(dyn Fn(&str) -> String + Sync),
) -> Result<String, JobError> {
    let a = sqlx::query("SELECT * FROM assignments WHERE id = $1").bind(aid).fetch_one(pool).await?;
    let course_type: String = a.get("context_type");
    let course_id: i64 = a.get("context_id");
    let mut x = Bx::nested(level);
    x.opt_s("title", a.get::<Option<String>, _>("title").as_deref());
    if let Some(tze) = a.get::<Option<String>, _>("time_zone_edited").filter(|s| !s.trim().is_empty()) {
        x.s("time_zone_edited", &tze);
    }
    x.opt_s("due_at", dt(a.get("due_at")).as_deref());
    x.opt_s("lock_at", dt(a.get("lock_at")).as_deref());
    x.opt_s("unlock_at", dt(a.get("unlock_at")).as_deref());
    if user_present {
        // locked_by_module_item? never holds for the course admins who export
        x.b("module_locked", false);
    }
    if let Some(d) = a.get::<Option<chrono::NaiveDate>, _>("all_day_date") {
        x.s("all_day_date", &d.format("%Y-%m-%d").to_string());
    }
    if let Some(d) = dt(a.get("peer_reviews_due_at")) {
        x.s("peer_reviews_due_at", &d);
    }
    if let Some(gid) = a.get::<Option<i64>, _>("assignment_group_id") {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM assignment_groups WHERE id = $1)")
            .bind(gid)
            .fetch_one(pool)
            .await?;
        let gk = key(&format!("assignment_group_{gid}"));
        if exists && selection.export_object("assignment_groups", &gk, false) {
            x.s("assignment_group_identifierref", &gk);
        }
    }
    if let Some(gsid) = a.get::<Option<i64>, _>("grading_standard_id") {
        let gs: Option<(Option<String>, Option<i64>)> =
            sqlx::query_as("SELECT context_type, context_id FROM grading_standards WHERE id = $1")
                .bind(gsid)
                .fetch_optional(pool)
                .await?;
        if let Some((ct, cid)) = gs {
            if ct.as_deref() == Some(course_type.as_str()) && cid == Some(course_id) {
                let gk = key(&format!("grading_standard_{gsid}"));
                if selection.export_object("grading_standards", &gk, false) {
                    x.s("grading_standard_identifierref", &gk);
                }
            } else {
                x.i("grading_standard_external_identifier", gsid);
            }
        }
    }
    x.opt_s("workflow_state", a.get::<Option<String>, _>("workflow_state").as_deref());

    // has_one :rubric_association (purpose grading, oldest), has_one :rubric through it (active)
    let ra = sqlx::query(
        "SELECT ra.workflow_state, ra.use_for_grading, ra.hide_points, ra.hide_outcome_results, ra.hide_score_total,
                ra.summary_data, r.id AS rubric_id, r.context_type AS r_ctx_type, r.context_id AS r_ctx_id,
                r.workflow_state AS r_state
         FROM rubric_associations ra JOIN rubrics r ON r.id = ra.rubric_id
         WHERE ra.association_type = 'Assignment' AND ra.association_id = $1 AND ra.purpose = 'grading'
         ORDER BY ra.created_at LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    if let Some(ra) = ra.filter(|r| r.get::<Option<String>, _>("workflow_state").as_deref() != Some("deleted")) {
        let rid: i64 = ra.get("rubric_id");
        x.s("rubric_identifierref", &key(&format!("rubric_{rid}")));
        if ra.get::<Option<String>, _>("r_ctx_type").as_deref() != Some(course_type.as_str())
            || ra.get::<Option<i64>, _>("r_ctx_id") != Some(course_id)
        {
            x.i("rubric_external_identifier", rid);
        }
        x.opt_b("rubric_use_for_grading", ra.get("use_for_grading"));
        x.b("rubric_hide_points", ra.get::<Option<bool>, _>("hide_points").unwrap_or(false));
        x.b("rubric_hide_outcome_results", ra.get::<Option<bool>, _>("hide_outcome_results").unwrap_or(false));
        x.b("rubric_hide_score_total", ra.get::<Option<bool>, _>("hide_score_total").unwrap_or(false));
        let summary = settings::yaml_hash_entries(ra.get::<Option<String>, _>("summary_data").as_deref());
        if let Some(R::Hash(saved) | R::HashWithIndifferentAccess(saved)) = settings::hash_get(&summary, "saved_comments") {
            x.open("saved_rubric_comments", &[]);
            for (k, vals) in saved {
                let k = super::cc_course::rv_s(k).unwrap_or_default();
                if let R::Array(vals) = vals {
                    for v in vals {
                        x.tag_a("comment", &[("criterion_id", &k)], super::cc_course::rv_s(v).as_deref());
                    }
                }
            }
            x.close();
        }
    }

    noop_overrides(&mut x, pool, "assignment_id = $1 AND quiz_id IS NULL", aid).await?;
    let quiz: Option<i64> = sqlx::query_scalar("SELECT id FROM quizzes WHERE assignment_id = $1 ORDER BY id LIMIT 1")
        .bind(aid)
        .fetch_optional(pool)
        .await?;
    if let Some(qid) = quiz {
        x.s("quiz_identifierref", &key(&format!("quizzes:quiz_{qid}")));
    }
    let exts = match canvas_core::yaml::decode_ruby(a.get::<Option<String>, _>("allowed_extensions").as_deref().unwrap_or("")) {
        Ok(R::Array(items)) => Some(items.iter().filter_map(super::cc_course::rv_s).collect::<Vec<_>>().join(",")),
        // a nil column reads as `[]` (`serialize ..., type: Array`)
        _ => Some(String::new()),
    };
    x.opt_s("allowed_extensions", exts.as_deref());
    let gcid: Option<i64> = a.get("group_category_id");
    x.b("has_group_category", gcid.is_some());
    if let Some(gcid) = gcid {
        let name: Option<Option<String>> = sqlx::query_scalar("SELECT name FROM group_categories WHERE id = $1")
            .bind(gcid)
            .fetch_optional(pool)
            .await?;
        if let Some(name) = name {
            x.opt_s("group_category", name.as_deref());
        }
    }
    // `node.tag!(att, value) if value == false || value.present?`
    let float = |c: &str| a.try_get::<Option<f64>, _>(c).ok().flatten().map(rf);
    let int = |c: &str| a.try_get::<Option<i32>, _>(c).ok().flatten().map(|v| v.to_string());
    let boolean = |c: &str| a.try_get::<Option<bool>, _>(c).ok().flatten().map(|v| v.to_string());
    let string = |c: &str| a.try_get::<Option<String>, _>(c).ok().flatten().filter(|s| !s.trim().is_empty());
    let atts: [(&str, Option<String>); 26] = [
        ("points_possible", float("points_possible")),
        ("grading_type", string("grading_type")),
        ("all_day", boolean("all_day")),
        ("submission_types", string("submission_types")),
        ("position", int("position")),
        ("turnitin_enabled", boolean("turnitin_enabled")),
        ("vericite_enabled", boolean("vericite_enabled")),
        ("peer_review_count", int("peer_review_count")),
        ("peer_reviews", boolean("peer_reviews")),
        ("automatic_peer_reviews", boolean("automatic_peer_reviews")),
        ("anonymous_peer_reviews", boolean("anonymous_peer_reviews")),
        ("grade_group_students_individually", boolean("grade_group_students_individually")),
        ("freeze_on_copy", boolean("freeze_on_copy")),
        ("omit_from_final_grade", boolean("omit_from_final_grade")),
        ("hide_in_gradebook", boolean("hide_in_gradebook")),
        ("intra_group_peer_reviews", boolean("intra_group_peer_reviews")),
        ("only_visible_to_overrides", boolean("only_visible_to_overrides")),
        ("post_to_sis", boolean("post_to_sis")),
        ("moderated_grading", boolean("moderated_grading")),
        ("grader_count", int("grader_count")),
        ("grader_comments_visible_to_graders", boolean("grader_comments_visible_to_graders")),
        ("anonymous_grading", boolean("anonymous_grading")),
        ("graders_anonymous_to_graders", boolean("graders_anonymous_to_graders")),
        ("grader_names_visible_to_final_grader", boolean("grader_names_visible_to_final_grader")),
        ("anonymous_instructor_annotations", boolean("anonymous_instructor_annotations")),
        ("allowed_attempts", int("allowed_attempts")),
    ];
    for (att, v) in atts {
        if let Some(v) = v {
            x.s(att, &v);
        }
    }
    let tag = sqlx::query(
        "SELECT ct.content_type, ct.content_id, ct.url, ct.new_tab, ct.external_data, ct.link_settings,
                t.context_type AS t_ctx_type, t.context_id AS t_ctx_id
         FROM content_tags ct
         LEFT JOIN context_external_tools t ON ct.content_type = 'ContextExternalTool' AND t.id = ct.content_id
         WHERE ct.context_type = 'Assignment' AND ct.context_id = $1 ORDER BY ct.id LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    if let Some(t) = tag {
        if let (Some("ContextExternalTool"), Some(tid)) = (t.get::<Option<String>, _>("content_type").as_deref(), t.get::<Option<i64>, _>("content_id")) {
            match t.get::<Option<String>, _>("t_ctx_type") {
                Some(ct) if ct == course_type && t.get::<Option<i64>, _>("t_ctx_id") == Some(course_id) => {
                    x.s("external_tool_identifierref", &key(&format!("context_external_tool_{tid}")));
                }
                Some(_) => x.i("external_tool_external_identifier", tid),
                None => {}
            }
        }
        x.opt_s("external_tool_url", t.get::<Option<String>, _>("url").as_deref());
        if let Some(j) = yaml_json(t.get::<Option<String>, _>("external_data").as_deref()) {
            x.s("external_tool_data_json", &to_json(&j));
        }
        if let Some(j) = yaml_json(t.get::<Option<String>, _>("link_settings").as_deref()) {
            x.s("external_tool_link_settings_json", &to_json(&j));
        }
        x.opt_b("external_tool_new_tab", t.get("new_tab"));
        if let Some(ctx_id) = a.get::<Option<String>, _>("lti_context_id") {
            let uuid: Option<String> = sqlx::query_scalar(
                "SELECT lookup_uuid::text FROM lti_resource_links
                 WHERE resource_link_uuid::text = $1 AND context_type = 'Assignment' AND context_id = $2 LIMIT 1",
            )
            .bind(&ctx_id)
            .bind(aid)
            .fetch_optional(pool)
            .await?;
            if let Some(u) = uuid {
                x.s("resource_link_lookup_uuid", &u);
            }
        }
    }
    if a.get::<Option<bool>, _>("turnitin_enabled").unwrap_or(false) || a.get::<Option<bool>, _>("vericite_enabled").unwrap_or(false) {
        let ts = yaml_json(a.get::<Option<String>, _>("turnitin_settings").as_deref()).unwrap_or(serde_json::json!({}));
        x.s("turnitin_settings", &to_json(&ts));
    }
    if let Some(nq) = yaml_json(a.get::<Option<String>, _>("settings").as_deref()).and_then(|s| s.get("new_quizzes").cloned()) {
        if let Some(t) = nq.get("type").filter(|v| !v.is_null()) {
            x.s("new_quizzes_type", t.as_str().map(String::from).unwrap_or_else(|| t.to_string()).as_str());
        }
        if let Some(ap) = nq.get("anonymous_participants").filter(|v| !v.is_null()) {
            x.s("new_quizzes_anonymous_participants", ap.as_str().map(String::from).unwrap_or_else(|| ap.to_string()).as_str());
        }
    }
    let pp: Option<bool> = sqlx::query_scalar("SELECT post_manually FROM post_policies WHERE assignment_id = $1 ORDER BY id LIMIT 1")
        .bind(aid)
        .fetch_optional(pool)
        .await?;
    if let Some(pm) = pp {
        x.open("post_policy", &[]);
        x.b("post_manually", pm);
        x.close();
    }
    let items = sqlx::query(
        "SELECT coupled, tag, resource_id, extensions, client_id, label, score_maximum::float8 AS score_maximum, workflow_state
         FROM lti_line_items WHERE assignment_id = $1 ORDER BY id",
    )
    .bind(aid)
    .fetch_all(pool)
    .await?;
    if !items.is_empty() {
        let has_tool_tag: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1)")
            .bind(aid)
            .fetch_one(pool)
            .await?;
        let name: Option<String> = a.get("title");
        let points: Option<f64> = a.get("points_possible");
        x.open("line_items", &[]);
        for li in items.iter().filter(|li| li.get::<Option<String>, _>("workflow_state").as_deref() == Some("active")) {
            x.open("line_item", &[]);
            x.opt_b("coupled", li.get("coupled"));
            if let Some(t) = li.get::<Option<String>, _>("tag") {
                x.s("tag", &t);
            }
            if let Some(r) = li.get::<Option<String>, _>("resource_id") {
                x.s("resource_id", &r);
            }
            if let Some(e) = li.try_get::<Option<serde_json::Value>, _>("extensions").ok().flatten().filter(|e| e.as_object().is_some_and(|o| !o.is_empty())) {
                x.s("extensions", &to_json(&e));
            }
            if !has_tool_tag {
                if let Some(c) = li.get::<Option<i64>, _>("client_id") {
                    x.i("client_id", c);
                }
            }
            let label: Option<String> = li.get("label");
            if label != name {
                x.opt_s("label", label.as_deref());
            }
            let sm: Option<f64> = li.get("score_maximum");
            if sm != points {
                x.opt_f("score_maximum", sm);
            }
            x.close();
        }
        x.close();
    }
    if let Some(att) = a.try_get::<Option<i64>, _>("annotatable_attachment_id").ok().flatten() {
        let st: Option<String> = a.get("submission_types");
        let live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attachments WHERE id = $1)").bind(att).fetch_one(pool).await?;
        if live && st.as_deref().is_some_and(|s| s.split(',').any(|t| t == "student_annotation")) {
            x.s("annotatable_attachment_migration_id", &key(&format!("attachment_{att}")));
        }
    }
    Ok(x.finish())
}

/// `<assignment_overrides>` with the active Noop overrides matching `cond`.
pub(super) async fn noop_overrides(x: &mut Bx, pool: &PgPool, cond: &str, id: i64) -> Result<(), JobError> {
    x.open("assignment_overrides", &[]);
    let overrides = sqlx::query(
        &format!("SELECT * FROM assignment_overrides WHERE {cond} AND workflow_state = 'active' AND set_type = 'Noop' ORDER BY id"),
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    for o in &overrides {
        let mut attrs: Vec<(String, String)> = Vec::new();
        if let Some(v) = o.get::<Option<String>, _>("set_type") {
            attrs.push(("set_type".into(), v));
        }
        if let Some(v) = o.get::<Option<i64>, _>("set_id") {
            attrs.push(("set_id".into(), v.to_string()));
        }
        if let Some(v) = o.get::<Option<String>, _>("title") {
            attrs.push(("title".into(), v));
        }
        for f in ["due_at", "unlock_at", "lock_at"] {
            if o.get::<Option<bool>, _>(format!("{f}_overridden").as_str()).unwrap_or(false) {
                if let Some(v) = o.get::<Option<NaiveDateTime>, _>(f) {
                    attrs.push((f.into(), v.format("%Y-%m-%d %H:%M:%S UTC").to_string()));
                }
            }
        }
        let refs: Vec<(&str, &str)> = attrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        x.tag_a("override", &refs, None);
    }
    x.close();
    Ok(())
}
