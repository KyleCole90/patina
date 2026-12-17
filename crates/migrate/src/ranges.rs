//! CanvasOperations first walks the model's unfiltered primary keys, then
//! tests the operation scope within each inclusive range before enqueueing.
use crate::{Result, content, jobs};
use canvas_jobs::{
    queue::Strand,
    registry::Call,
    ruby::{PerformableMethod as Method, RubyOptions, RubyValue as R},
};
use sqlx::{PgConnection, query_scalar};

async fn cluster(db: &mut PgConnection) -> Result<String> {
    jobs::server_id(db).await
}

async fn next(
    db: &mut PgConnection,
    table: &str,
    after: i64,
    size: i64,
) -> Result<Option<(i64, i64)>> {
    // All identifiers here are constants from the operation catalog or ASSETS.
    // AuthenticationProvider::SAML is an STI subclass. Even its unscoped
    // model relation starts at the first SAML provider, not a Canvas login.
    let sti = if table == "authentication_providers" {
        "AND auth_type='saml'"
    } else {
        ""
    };
    let first: Option<i64> = query_scalar(&format!(
        "SELECT id FROM {table} WHERE id>$1 {sti} ORDER BY id LIMIT 1"
    ))
    .bind(after)
    .fetch_optional(db)
    .await?;
    Ok(first.map(|min| (min, min.saturating_add(size))))
}

pub async fn assets(db: &mut PgConnection) -> Result<()> {
    for &(table, field, model, _) in content::ASSETS {
        if model == "Course" {
            continue;
        }
        let mut after = i64::MIN;
        while let Some((lo, hi)) = next(db, table, after, 100_000).await? {
            after = hi;
            let pm = Method::on_module(
                "DataFixup::AddAttachmentAssociationsToAllAssets",
                "filter_data_and_process",
            )
            .args(vec![
                R::Int(lo),
                R::Int(hi),
                R::Class(model.into()),
                R::Symbol(field.into()),
            ]);
            let strand_cluster = cluster(db).await?;
            jobs::send(
                db,
                pm,
                RubyOptions {
                    priority: 20,
                    strand: Strand::N(
                        "DataFixup::AddAttachmentAssociationsToAssets".into(),
                        Some(strand_cluster),
                    ),
                    ..Default::default()
                },
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn filter(db: &mut PgConnection, args: &[R]) -> Result<()> {
    let [R::Int(lo), R::Int(hi), R::Class(model), R::Symbol(field)] = args else {
        return Err("Invalid asset range".into());
    };
    let &(table, column, kind, _) = content::ASSETS
        .iter()
        .find(|(_, col, k, _)| *col == field && *k == model && *k != "Course")
        .ok_or("Unknown asset field")?;
    let ids:Vec<i64>=query_scalar(&format!("SELECT id FROM {table} WHERE id BETWEEN $1 AND $2 AND ({column} LIKE '%/files/%' OR {column} LIKE '%/media_attachments_iframe/%') ORDER BY id"))
        .bind(lo).bind(hi).fetch_all(&mut *db).await?;
    if !ids.is_empty() {
        content::associate(db, false, false, Some(&ids), Some((kind, column))).await?;
    }
    Ok(())
}

pub async fn schedule(db: &mut PgConnection, version: &str, call: &Call) -> Result<()> {
    let R::Object { class, ivars } = &call.receiver else {
        return Err("Expected data fixup".into());
    };
    let (table, size, predicate) = match version {
        "20260203134857" => (
            "developer_keys",
            5000,
            "scopes LIKE '%external_tools/:external_tool_id(/*full_path)%'",
        ),
        "20260210234646" => ("developer_keys", 5000, "public_jwk='[]'::jsonb"),
        "20260210235011" => ("lti_tool_configurations", 5000, "true"),
        "20260213115455" => (
            "lti_registrations",
            5000,
            "EXISTS (SELECT FROM lti_tool_configurations WHERE lti_registration_id=t.id)",
        ),
        "20260218150746" => (
            "attachment_associations",
            10000,
            "EXISTS (SELECT FROM attachments WHERE id=t.attachment_id AND file_state='deleted' AND replacement_attachment_id IS NOT NULL)",
        ),
        "20260227111852" => ("lti_context_controls", 5000, "path='.'"),
        "20260310150000" => (
            "courses",
            5000,
            "syllabus_body ~ 'external_link_icon|file_download_btn|ally-accessibility-score-indicator-image|preview_container|youtubed|instructure_inline_media_comment'",
        ),
        "20260311102627" => (
            "authentication_providers",
            5000,
            "auth_type='saml' AND NOT settings ? 'metadata'",
        ),
        "20260323000002" => (
            "lti_registration_account_bindings",
            5000,
            "workflow_state='on' AND EXISTS (SELECT FROM lti_registrations r WHERE r.id=t.registration_id AND r.account_id<>t.account_id AND r.account_id=(SELECT value::bigint FROM settings WHERE name='site_admin_account_id') AND r.workflow_state<>'deleted') AND NOT EXISTS(SELECT FROM lti_registrations r WHERE r.template_registration_id=t.registration_id AND r.account_id=t.account_id AND r.workflow_state<>'deleted')",
        ),
        "20260325201852" => (
            "accounts",
            5000,
            "root_account_id=0 AND workflow_state='active' AND NOT EXISTS(SELECT FROM lti_registrations r WHERE r.account_id=t.id AND r.template_registration_id=ANY($3) AND r.workflow_state='active')",
        ),
        "20260327120000" => (
            "lti_registrations",
            5000,
            "workflow_state='active' AND EXISTS (SELECT FROM lti_registration_account_bindings b WHERE b.registration_id=t.id AND b.account_id=t.account_id AND b.workflow_state='off')",
        ),
        "20260401000210" => (
            "attachments",
            100000,
            "EXISTS(SELECT FROM conversation_messages m WHERE attachment_ids<>'' AND t.id=ANY(string_to_array(m.attachment_ids,',')::bigint[]) AND NOT EXISTS(SELECT FROM attachment_associations aa WHERE aa.context_id=m.id AND aa.context_type='ConversationMessage' AND aa.attachment_id=t.id))",
        ),
        "20260422164602" => (
            "enrollments",
            5000,
            "type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment') AND workflow_state IN ('active','invited') AND EXISTS(SELECT FROM enrollment_states s JOIN courses c ON c.id=t.course_id JOIN enrollment_terms term ON term.id=c.enrollment_term_id WHERE s.enrollment_id=t.id AND s.state IN ('completed','inactive') AND s.state_is_current AND s.updated_at BETWEEN '2026-03-12 20:00' AND '2026-04-15 06:00' AND c.workflow_state='available' AND c.restrict_enrollments_to_course_dates AND (c.conclude_at IS NULL OR c.conclude_at>now()) AND term.end_at<now())",
        ),
        _ => return Err("Unexpected data fixup".into()),
    };
    let mut vars = ivars.clone();
    let forced = if version == "20260325201852" {
        let ids = crate::audit::forced_ids(db).await?;
        if ids.is_empty() {
            return Ok(());
        }
        vars.push(crate::audit::forced_records(&ids));
        Some(ids)
    } else {
        None
    };
    let sql = format!(
        "SELECT EXISTS(SELECT FROM {table} t WHERE id BETWEEN $1 AND $2 AND ({predicate}))"
    );
    let mut after = i64::MIN;
    while let Some((lo, hi)) = next(db, table, after, size).await? {
        after = hi;
        let mut query = query_scalar::<_, bool>(&sql).bind(lo).bind(hi);
        if let Some(ids) = &forced {
            query = query.bind(ids);
        }
        if !query.fetch_one(&mut *db).await? {
            continue;
        }
        let pm = Method::on_object(class, vars.clone(), "process_range")
            .args(vec![R::Int(lo), R::Int(hi)])
            .permanent_fail_cb("fail_with_error!");
        let strand = Strand::N(
            format!("{}/clusters/{}", jobs::operation_name(class), cluster(db).await?),
            None,
        );
        jobs::send(
            db,
            pm,
            RubyOptions {
                strand,
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}
