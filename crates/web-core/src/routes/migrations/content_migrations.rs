//! The part of `routes::migrations::content_migrations` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/migrations/content_migrations.rs.

use std::collections::HashMap;
use canvas_core::yaml::Value as YVal;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows as db;
use canvas_db::migrations_rows::{ContentMigrationRow, MigrationCourseRow};
use canvas_policy::Policy;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::{Perm, iso8601, iso8601_opt, parse_yaml_doc, plugin_title, uniq_i64, yaml_to_json, yval_truthy};
use crate::AppState;
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub async fn serialize_content_migrations(
    call: &Call,
    perm: &mut Perm<'_>,
    migrations: &[ContentMigrationRow],
    preflight_json: Option<Value>,
    includes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let me_uid = me.map(UserId);
    let sa = perm.site_admin;
    let is_site_admin = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me_uid, "read"))
        .await?;
    serialize_content_migrations_core(
        &call.ctx.app,
        &perm.env,
        sa,
        call.ctx.domain_root_account.id,
        me,
        is_site_admin,
        &call.origin,
        call.ctx.clock.now_naive(),
        migrations,
        preflight_json,
        includes,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn serialize_content_migrations_core(
    app: &AppState,
    flag_env: &canvas_flags::Env<'_>,
    site_admin: i64,
    domain_root_id: i64,
    me: Option<i64>,
    is_site_admin: bool,
    origin: &str,
    now: chrono::NaiveDateTime,
    migrations: &[ContentMigrationRow],
    preflight_json: Option<Value>,
    includes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let pool = app.db.default_pool();
    let include_audit = is_site_admin || includes.contains(&"audit_info");
    let disable_verified = match canvas_flags::Target::load(flag_env, ContextRef::Account(site_admin)).await? {
        Some(t) => flag_env.feature_enabled(&t, "disable_verified_content_export_links").await?,
        None => false,
    };
    let expire_days: i64 = db::setting_value(pool, "content_migrations_expire_after_days")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);

    let mig_ids: Vec<i64> = migrations.iter().map(|m| m.id).collect();
    let issue_counts = db::count_migration_issues_by_migration(pool, &mig_ids).await?;
    let progresses = db::find_progress_by_contexts(pool, "ContentMigration", &mig_ids).await?;

    // Collect source courses & attachments needed
    let mut source_ids = Vec::new();
    let mut att_ids = Vec::new();
    let parsed_ms: Vec<Option<YVal>> = migrations
        .iter()
        .map(|m| parse_yaml_doc(m.migration_settings.as_deref()))
        .collect();

    for (m, ms) in migrations.iter().zip(parsed_ms.iter()) {
        if let Some(sc_id) = m.source_course_id.or_else(|| {
            ms.as_ref().and_then(|v| {
                v.get("source_course_id").and_then(|sv| match sv {
                    YVal::Int(n) => Some(*n),
                    YVal::Str(s) => s.parse().ok(),
                    _ => None,
                })
            })
        }) {
            source_ids.push(sc_id);
        }
        if preflight_json.is_none() {
            if let Some(aid) = m.attachment_id {
                let expired = expire_days > 0 && m.created_at < now - TimeDelta::days(expire_days);
                if !expired {
                    att_ids.push(aid);
                }
            }
        }
    }

    let source_courses: HashMap<i64, MigrationCourseRow> =
        db::courses_by_ids(pool, &uniq_i64(source_ids))
            .await?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();

    // Load attachment rows once if any needed
    let att_ids = uniq_i64(att_ids);
    let att_ctx = if !att_ids.is_empty() {
        let need = AttachmentNeed {
            attachments: att_ids.clone(),
            now: Some(now),
            ..AttachmentNeed::default()
        };
        let arows = AttachmentRows::load(pool, &need, domain_root_id).await?;
        let fscope = arows.policy_scope(me, domain_root_id);
        let facts = load_files(pool, &fscope).await?;
        Some((arows, facts))
    } else {
        None
    };

    let mut out = Vec::with_capacity(migrations.len());
    for (idx, m) in migrations.iter().enumerate() {
        let ms = parsed_ms[idx].as_ref();
        let import_immediately = ms.is_some_and(|v| yval_truthy(v.get("import_immediately")));

        let raw_wf = m.workflow_state.as_str();
        let wf = if raw_wf == "created" {
            "pre_processing"
        } else if raw_wf == "pre_process_error" {
            "failed"
        } else if raw_wf == "exported" && !import_immediately {
            "waiting_for_select"
        } else if matches!(raw_wf, "exporting" | "importing" | "exported") {
            "running"
        } else if raw_wf == "imported" {
            "completed"
        } else {
            raw_wf
        };

        let mut obj = Map::new();
        obj.insert("id".into(), json!(m.id));
        obj.insert("user_id".into(), json!(m.user_id));
        obj.insert("workflow_state".into(), json!(wf));
        obj.insert("started_at".into(), iso8601_opt(m.started_at));
        obj.insert("finished_at".into(), iso8601_opt(m.finished_at));
        let mtype_str = m.migration_type.clone().or_else(|| {
            // `migration_settings["migration_type"]`: a plain Hash saved with
            // symbol keys misses, so only string keys count.
            ms.and_then(|v| v.as_hash())
                .and_then(|h| {
                    h.iter().find_map(|(k, v)| match k {
                        YVal::Str(k) if k == "migration_type" => v.as_str(),
                        _ => None,
                    })
                })
                .map(str::to_string)
        });
        obj.insert("migration_type".into(), json!(mtype_str));
        obj.insert("created_at".into(), json!(iso8601(m.created_at)));
        obj.insert(
            "migration_issues_url".into(),
            json!(format!(
                "{origin}/api/v1/courses/{}/content_migrations/{}/migration_issues",
                m.context_id, m.id
            )),
        );
        obj.insert(
            "migration_issues_count".into(),
            json!(issue_counts.get(&m.id).copied().unwrap_or(0)),
        );

        let for_course_copy = matches!(
            mtype_str.as_deref(),
            Some("course_copy_importer") | Some("master_course_import")
        );
        let import_qn = ms.is_some_and(|v| yval_truthy(v.get("import_quizzes_next")));
        let qn_mig = if import_qn && m.context_type.as_deref() == Some("Course") {
            match canvas_flags::Target::load(flag_env, ContextRef::Course(m.context_id)).await? {
                Some(t) => flag_env.feature_enabled(&t, "quizzes_next").await?,
                None => false,
            }
        } else {
            false
        };
        let include_att = !for_course_copy || qn_mig;
        let expired = expire_days > 0 && m.created_at < now - TimeDelta::days(expire_days);

        if let Some(ref pf) = preflight_json {
            obj.insert("pre_attachment".into(), pf.clone());
        } else if let (Some(aid), Some((arows, facts))) = (m.attachment_id, att_ctx.as_ref()) {
            if !expired && include_att && arows.attachments.contains_key(&aid) {
                let mut pf_flags = PolicyFlags::new(&app.flags);
                let url_opts = AttachmentUrlOpts::default();
                let opts = AttachmentOpts {
                    can_view_hidden_files: Some(true),
                    omit_verifier_in_app: disable_verified,
                    ..AttachmentOpts::default()
                };
                let att_val = pf_flags
                    .settle(flag_env, |features| {
                        let p = Policy::new(facts, features, now);
                        attachment_json(
                            &p,
                            arows,
                            me,
                            domain_root_id,
                            origin,
                            aid,
                            &url_opts,
                            &opts,
                        )
                    })
                    .await?;
                let att_val = super::export_attachment_json(att_val);
                obj.insert("attachment".into(), Value::Object(att_val));
            }
        }

        let sc_id = m.source_course_id.or_else(|| {
            ms.and_then(|v| {
                v.get("source_course_id").and_then(|sv| match sv {
                    YVal::Int(n) => Some(*n),
                    YVal::Str(s) => s.parse().ok(),
                    _ => None,
                })
            })
        });
        if let Some(source) = sc_id.and_then(|id| source_courses.get(&id)) {
            if Some(source.root_account_id) == m.root_account_id {
                obj.insert(
                    "settings".into(),
                    json!({
                        "source_course_id": source.id,
                        "source_course_name": source.name,
                        "source_course_html_url": format!("{origin}/courses/{}", source.id),
                    }),
                );
            }
        }

        if let Some(p) = progresses.get(&m.id) {
            obj.insert(
                "progress_url".into(),
                json!(format!("{origin}/api/v1/progress/{}", canvas_core::id::GlobalId(p.id).to_param())),
            );
        }

        if let Some(title) = plugin_title(mtype_str.as_deref()) {
            obj.insert("migration_type_title".into(), json!(title));
        }

        if include_audit {
            let ms_json = ms.map(yaml_to_json).unwrap_or_else(|| json!({}));
            let prog_val = if m.workflow_state == "created" {
                Value::Null
            } else {
                let mut mp = m.progress.unwrap_or(0.0);
                if for_course_copy {
                    mp *= 0.6;
                    if let Some(ce) = db::find_content_export_for_migration(
                        pool,
                        m.id,
                        m.source_course_id,
                        m.attachment_id,
                    )
                    .await?
                    {
                        mp += ce.progress.unwrap_or(0.0) * 0.4;
                    }
                }
                json!(mp)
            };
            obj.insert(
                "audit_info".into(),
                json!({
                    "id": m.id,
                    "user_id": m.user_id,
                    "migration_settings": ms_json,
                    "started_at": iso8601_opt(m.started_at),
                    "finished_at": iso8601_opt(m.finished_at),
                    "created_at": iso8601(m.created_at),
                    "updated_at": iso8601(m.updated_at),
                    "progress": prog_val,
                    "context_type": m.context_type,
                    "source_course_id": m.source_course_id,
                    "migration_type": mtype_str,
                }),
            );
        }

        out.push(Value::Object(obj));
    }
    Ok(out)
}
