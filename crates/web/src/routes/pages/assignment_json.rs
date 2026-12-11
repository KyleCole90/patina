//! The `assignment` key of `wiki_page_json` in conditional-release courses.

use std::collections::HashMap;

use canvas_db::pages_store::CourseRow;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::AccountId;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::{Unported, View};
use serde_json::Value;

use super::PageContext;
use crate::api::{Call, Fallback};
use crate::page::{Req, Shell};
use crate::policy_flags::PolicyFlags;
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
                            .ok_or(Unported("wiki_page assignment_json overrides"))?,
                        None => vec![],
                    };
                    aj.insert(
                        "assignment_overrides".into(),
                        Value::Array(av.assignment_overrides_json(&ovs)?),
                    );
                    Ok((aid, Value::Object(aj)))
                })
                .collect::<Result<Vec<_>, Unported>>()
        }))
        .await?
        .map_err(Fallback::from)?;
    out.extend(list);
    Ok(out)
}

/// HTML-route sibling of `page_assignments_json` for `WikiPagesController` (`Req` + `Shell`).
pub(super) async fn page_assignments_json_for_req(
    req: &Req,
    shell: &Shell,
    course: &CourseRow,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    let mut out = HashMap::new();
    let ctx = PageContext::Course(course.clone());
    if !ctx.conditional_release() || assignment_ids.is_empty() {
        return Ok(out);
    }
    let pool = req.ctx.app.db.default_pool();
    let me = Some(shell.user.id);
    let domain_root = shell.root.id;
    let now = req.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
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
        if !a.submission_types.as_deref().unwrap_or("").contains("wiki_page") {
            continue;
        }
        kept.push(aid);
    }
    if kept.is_empty() {
        return Ok(out);
    }
    let (mut gscope, cw_scope): (GroupScope, CourseworkScope) = rows.policy_scopes(me, domain_root);
    gscope
        .accounts
        .extend([AccountId(shell.site_admin), AccountId(domain_root)]);
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &cw_scope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(domain_root),
        local: req.ctx.app.test_mode,
    };
    let enc_key = req
        .ctx
        .app
        .encryption_keys.current().as_str();
    let jwt_key = jwt_encryption_key()?;
    let _ = FlagTarget::load;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let zone = shell.zone()?;
    let list = pflags
        .settle(&fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = Policy::new(&facts, fl, now);
            let v = View {
                p: &p,
                rows: &rows.base,
                viewer: me,
                domain_root,
                origin: &shell.base_url,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: enc_key,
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
                            .ok_or(Unported("wiki_page assignment_json overrides"))?,
                        None => vec![],
                    };
                    aj.insert(
                        "assignment_overrides".into(),
                        Value::Array(av.assignment_overrides_json(&ovs)?),
                    );
                    Ok((aid, Value::Object(aj)))
                })
                .collect::<Result<Vec<_>, Unported>>()
        }))
        .await?
        .map_err(Fallback::from)?;
    out.extend(list);
    Ok(out)
}
