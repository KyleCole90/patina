//! Assignment child objects and connections shared by direct and course reads.
use super::super::super::people::page;
use super::*;
use crate::api::raised;
use crate::routes::graphql::assets;
use canvas_db::speedgrader_rows as sg;

pub(super) fn supported(f: &Sel) -> bool {
    if !f.sub {
        return false;
    }
    let fields: &[&str] = match f.name.as_str() {
        "assignmentOverrides" | "graderIdentitiesConnection" | "ltiAssetProcessorsConnection" => {
            return f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str())) && no_arguments(f);
        }
        "scoreStatistic" => &[
            "minimum", "maximum", "median", "count", "lowerQ", "upperQ", "mean",
        ],
        "rubricAssociation" => &[
            "_id",
            "associationId",
            "associationType",
            "hidePoints",
            "hideScoreTotal",
            "hideOutcomeResults",
            "useForGrading",
            "savedComments",
        ],
        "anonymousStudentIdentities" => &["name", "position", "anonymousId"],
        "scheduledPost" => &["_id", "postCommentsAt", "postGradesAt"],
        "assignedToDates" => &[
            "base",
            "id",
            "title",
            "set",
            "dueAt",
            "unlockAt",
            "lockAt",
            "peerReviewDates",
        ],
        "lockInfo" => &["isLocked", "canView", "lockedObject", "module", "unlockAt", "lockAt"],
        "autoGradeAssignmentIssues" | "autoGradeEligibility" => &["message", "level", "issues"],
        "checkpoints" => {
            return f.args.is_empty()
                && f.children.iter().all(|c| {
                    (c.args.is_empty()
                        || c.name == "assignmentOverrides"
                            && c.args.iter().all(|(k, _)| PAGING.contains(&k.as_str())))
                        && no_arguments(c)
                });
        }
        "moderatedGrading" => {
            return f.args.is_empty()
                && f.children
                    .iter()
                    .all(|c| plain(c) || c.name == "finalGrader" && reference(c));
        }
        _ => return false,
    };
    f.args.is_empty()
        && no_arguments(f)
        && f.children
            .iter()
            .all(|c| c.name == "__typename" || fields.contains(&c.name.as_str()))
}

fn no_arguments(f: &Sel) -> bool {
    f.children
        .iter()
        .all(|c| c.args.is_empty() && no_arguments(c))
}

pub(super) async fn restricted(req: &GqlRequest, course: &Course) -> Result<bool, Fallback> {
    let env = crate::routes::graphql::flag_env(&req.call).await?;
    crate::routes::gradebook::restrict_quantitative_data(
        req.call.ctx.app.db.default_pool(),
        &env,
        &req.call.ctx.app.flags,
        &canvas_policy::facts::Settings::parse(course.row.settings.as_deref()),
        course.row.root_account_id,
        course.row.account_id,
        req.user_id,
        req.call.ctx.clock.now_naive(),
    )
    .await
}

pub(super) async fn rubric(
    req: &GqlRequest,
    a: &assignments::Assignment,
    r: &rows::RubricAssociationWithRubricRow,
    c: &Sel,
) -> Result<Value, Fallback> {
    let (hide, summary) =
        teacher_db::rubric_details(req.call.ctx.app.db.default_pool(), r.association_id)
            .await
            .map_err(db_err)?;
    let saved = summary
        .as_deref()
        .map(raised::yaml)
        .transpose()?
        .as_ref()
        .map(raised::yaml_as_json)
        .transpose()?
        .and_then(|v| {
            v.get("saved_comments")
                .filter(|v| !v.is_null())
                .map(Value::to_string)
        });
    let hide_points = r.hide_points
        || (c.children.iter().any(|f| f.name == "hidePoints")
            && restricted(
                req,
                &Course::load(req, a.context_id)
                    .await?
                    .ok_or_else(|| unported(c))?,
            )
            .await?);
    Ok(
        json!({"__typename":"RubricAssociation","_id":r.association_id.to_string(),"associationId":a.id.to_string(),
       "associationType":"Assignment","hidePoints":hide_points,"hideScoreTotal":r.hide_score_total,
       "hideOutcomeResults":hide,"savedComments":saved,"useForGrading":r.use_for_grading}),
    )
}

async fn overrides(req: &GqlRequest, id: i64, f: &Sel) -> Result<Vec<Value>, Fallback> {
    if !req.authenticated {
        return Ok(vec![]);
    }
    let row = reads::student_assignment(req.call.ctx.app.db.default_pool(), id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(f))?;
    let (_, admin) = ops_reads::assignment_can_read(req, &row).await?;
    teacher::override_nodes(req, &row, admin).await
}

pub(super) async fn dates(
    req: &GqlRequest,
    a: &assignments::Assignment,
    f: &Sel,
) -> Result<Value, Fallback> {
    use canvas_db::assignments_store as store;
    let pool = req.call.ctx.app.db.default_pool();
    let mut result = Vec::new();
    let mut everyone = None;
    let mut sections = 0;
    let visible = if req.authenticated {
        overrides(req, a.id, f).await?
    } else {
        store::all_active_overrides_for_assignment(pool,a.id).await.map_err(db_err)?.into_iter().map(|o|json!({
            "_id":o.id.to_string(),"setId":o.set_id.map(|id|id.to_string()),"setType":o.set_type,"title":o.title,
            "unassignItem":o.unassign_item,"dueAt":opt_iso8601(o.due_at),"lockAt":opt_iso8601(o.lock_at),"unlockAt":opt_iso8601(o.unlock_at)
        })).collect()
    };
    for o in visible {
        if o["unassignItem"] == true {
            continue;
        }
        let date = json!({"__typename":"DateHash","id":o["_id"],"title":o["title"],"dueAt":o["dueAt"],
            "lockAt":o["lockAt"],"unlockAt":o["unlockAt"],"set":{"__typename":"DateHashSet","id":o["setId"],"type":o["setType"]}});
        if o["setType"] == "Course" {
            everyone = Some(date);
            continue;
        }
        if o["setType"] == "CourseSection" {
            sections += 1;
        }
        result.push(date);
    }
    let covered = sections > 0
        && store::course_active_section_count(pool, a.context_id)
            .await
            .map_err(db_err)?
            == sections;
    if !covered {
        if everyone.is_none()
            && !a.only_visible_to_overrides
            && (result.is_empty()
                || !req.authenticated
                || ops_reads::course_rights_pair(req, a.context_id, "read_as_admin", "read")
                    .await?
                    .0)
        {
            everyone = Some(
                json!({"__typename":"DateHash","base":true,"dueAt":opt_iso8601(a.due_at),
                "unlockAt":opt_iso8601(a.unlock_at),"lockAt":opt_iso8601(a.lock_at)}),
            );
        }
        if let Some(mut date) = everyone {
            date["title"] = json!(if result.is_empty() {
                "Everyone"
            } else {
                "Everyone else"
            });
            result.push(date);
        }
    }
    if a.kind == "Assignment"
        && a.peer_reviews
        && ops_reads::flag_on_course(req, a.context_id, "peer_review_allocation_and_grading")
            .await?
        && let Some(peer) = rows::find_peer_review_sub_assignment_dates(pool, a.id)
            .await
            .map_err(db_err)?
    {
        let children = store::direct_active_overrides_for_assignment(pool, peer.id)
            .await
            .map_err(db_err)?;
        for date in &mut result {
            let parent = date["id"].as_str().and_then(|s| s.parse::<i64>().ok());
            let (due, lock, unlock) = match children
                .iter()
                .find(|o| parent.is_some() && parent == o.parent_override_id)
            {
                Some(o) => (o.due_at, o.lock_at, o.unlock_at),
                None => (peer.due_at, peer.lock_at, peer.unlock_at),
            };
            date["peerReviewDates"] = json!({"__typename":"PeerReviewDates","dueAt":opt_iso8601(due),"lockAt":opt_iso8601(lock),"unlockAt":opt_iso8601(unlock)});
        }
    }
    Ok(Value::Array(result))
}

async fn checkpoints(req: &GqlRequest, op: &Op, id: i64, f: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let row = reads::student_assignment(pool, id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(f))?;
    let course = Course::load(req, row.context_id)
        .await?
        .ok_or_else(|| unported(f))?;
    if !ops_reads::flag_on(req, course.row.account_id, "discussion_checkpoints").await? {
        return Ok(Value::Null);
    }
    let ids = assignments::sub_assignments_for_parents(pool, &[id])
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(_, id)| id)
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut children = assignments::assignments(pool, &ids).await.map_err(db_err)?;
    children.sort_by(|a, b| b.sub_assignment_tag.cmp(&a.sub_assignment_tag));
    for child in children {
        let mut node = json!({"__typename":"Checkpoint","tag":child.sub_assignment_tag,"name":child.title,
            "dueAt":opt_iso8601(child.due_at),"unlockAt":opt_iso8601(child.unlock_at),"lockAt":opt_iso8601(child.lock_at),
            "onlyVisibleToOverrides":child.only_visible_to_overrides,"pointsPossible":child.points_possible});
        teacher::apply_dates(req, child.context_id, child.id, &mut node).await?;
        for c in &f.children {
            match c.name.as_str() {
                "assignedToDates" => node["assignedToDates"] = dates(req, &child, c).await?,
                "assignmentOverrides" => {
                    node["assignmentOverrides"] = page(
                        req,
                        op,
                        "AssignmentOverride",
                        &overrides(req, child.id, c).await?,
                        c,
                    )
                }
                _ => (),
            }
        }
        result.push(node);
    }
    Ok(Value::Array(result))
}

async fn graders(req: &GqlRequest, id: i64, f: &Sel) -> Result<Option<Vec<Value>>, Fallback> {
    use crate::routes::speedgrader::common::{
        SgPerm, can_view_other_grader_identities, permits_moderation,
    };
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    let Some(user) = req.viewer_id() else {
        return Ok(None);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let a = sg::assignment_by_id(pool, id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(f))?;
    if !a.moderated_grading {
        return Ok(None);
    }
    let course = sg::course_by_id(pool, a.context_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(f))?;
    let scope = GroupScope {
        users: vec![UserId(user)],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&req.call, &scope).await?;
    let rows = sg::moderation_graders_for_assignment(pool, id)
        .await
        .map_err(db_err)?;
    if !rows.iter().any(|r| r.user_id == user)
        && !perm.ask(|p| permits_moderation(p, &a, user)).await?
    {
        return Ok(None);
    }
    let visible = perm
        .ask(|p| can_view_other_grader_identities(p, &a, user))
        .await?;
    Ok(Some(rows.into_iter().filter(|r|r.slot_taken).enumerate().map(|(i,r)|{
        let name=if visible {r.user_name}else{Some(format!("Grader {}",i+1))};
        json!({"__typename":"GraderIdentity","anonymousId":r.anonymous_id,"position":i+1,"name":name})
    }).collect()))
}

pub(super) async fn connections(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    sel: &Sel,
    out: &mut Value,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    for f in sel.children.iter().filter(|f| applies(f, "Assignment")) {
        let (kind, items) = match f.name.as_str() {
            "checkpoints" => {
                out[&f.key] = settings::select(f, &checkpoints(req, op, id, f).await?);
                continue;
            }
            "assignmentOverrides" => ("AssignmentOverride", overrides(req, id, f).await?),
            "graderIdentitiesConnection" => match graders(req, id, f).await? {
                Some(items) => ("GraderIdentity", items),
                None => {
                    out[&f.key] = Value::Null;
                    continue;
                }
            },
            "ltiAssetProcessorsConnection" => {
                let a = reads::student_assignment(pool, id)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| unported(f))?;
                let course = Course::load(req, a.context_id)
                    .await?
                    .ok_or_else(|| unported(f))?;
                if !ops_reads::flag_on(req, course.row.root_account_id, "lti_asset_processor")
                    .await?
                {
                    out[&f.key] = Value::Null;
                    continue;
                }
                (
                    "LtiAssetProcessor",
                    assets::processors(req, &[id], true, true)
                        .await?
                        .remove(&id)
                        .unwrap_or_default(),
                )
            }
            _ => continue,
        };
        out[&f.key] = settings::select(f, &page(req, op, kind, &items, f));
    }
    Ok(())
}
