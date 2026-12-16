//! The `assignment` key of `wiki_page_json` in conditional-release courses.

pub use canvas_web_core::routes::pages::assignment_json::*;
use std::collections::HashMap;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::{ProjectionError, View};
use serde_json::Value;

use super::PageContext;
use crate::api::{Call, Fallback};
use crate::routes::calendar::assignments_cal::{CwCalPerm, encryption_key, jwt_encryption_key};

/// `assignment_json(wiki_page.assignment, current_user, session, {})` plus
/// `assignment_overrides_json(assignment.overrides_for(user, ensure_set_not_empty: true))`
/// for each page id with an assignment, keyed by assignment id. `None` when the
/// context isn't a conditional-release course (Rails leaves the key out).
pub(super) async fn page_assignments_json(
    call: &Call,
    ctx: &PageContext,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    let mut out = HashMap::new();
    if !ctx.conditional_release() || assignment_ids.is_empty() {
        return Ok(out);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(ctx.id()),
        assignments: assignment_ids.to_vec(),
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let mut kept = Vec::new();
    for &aid in assignment_ids {
        // `for_assignment?`: a dangling `assignment_id` loads no assignment
        let Some(a) = rows.assignments.get(&aid) else {
            continue;
        };
        // `Submittable#for_assignment?`
        if !a.submission_types.as_deref().unwrap_or("").contains("wiki_page") {
            continue;
        }
        kept.push(aid);
    }
    if kept.is_empty() {
        return Ok(out);
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, domain_root);
    let mut perm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let list = perm
        .ask(|p| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let v = View {
                p,
                rows: &rows.base,
                viewer: me,
                domain_root,
                origin: &call.origin,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            kept.iter()
                .map(|&aid| {
                    let mut aj = av.assignment_json(&AssignmentArgs {
                        assignment: aid,
                        ..AssignmentArgs::default()
                    })?;
                    let ovs = match me {
                        Some(uid) => av
                            .overrides_for_viewer(aid, uid)
                            .ok_or(ProjectionError::Missing("wiki_page assignment_json overrides"))?,
                        None => vec![],
                    };
                    aj.insert(
                        "assignment_overrides".into(),
                        Value::Array(av.assignment_overrides_json(&ovs)?),
                    );
                    Ok((aid, Value::Object(aj)))
                })
                .collect::<Result<Vec<_>, ProjectionError>>()
        }))
        .await?
        .map_err(Fallback::from)?;
    out.extend(list);
    Ok(out)
}
