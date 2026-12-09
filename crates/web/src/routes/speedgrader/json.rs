//! `GET /courses/{course_id}/gradebook/speed_grader.json`
//! (`GradebooksController#speed_grader` `format.json` / `SpeedGrader::Assignment#json`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml;
use canvas_db::page_env_store as penv;
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::common::{
    DEFAULT_AVATAR_FALLBACK, GradingRole, Outcome, SgPerm, account_service_enabled,
    anonymize_students, anonymous_participants,
    anonymous_student_identities, can_be_moderated_grader, can_view_other_grader_comments,
    can_view_other_grader_identities, course_account_membership_allows, course_allows_speed_grader,
    course_grants_any, filter_speed_grader_by_student_group, filter_visible_comments,
    get_gradebook_settings, global_id, grade_as_group,
    grader_ids_to_anonymous_ids, grading_role, is_quiz_lti, json_f64, map_by_id, not_found,
    opt_time, parse_id_or_404, provisional_grade_attributes, require_user,
    rubric_assessment_as_json, unauthorized, unique_i64s, visible_student_enrollments, yaml_to_json,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};

pub async fn speed_grader_json_route(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    api::serve(app, req, move |call| async move {
        let res = speed_grader_json_action(call, course_id).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

pub(crate) async fn speed_grader_json_action(call: Call, course_raw: String) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return Ok(not_found(&call));
    };

    let account_chain = penv::account_chain_settings(pool, course.account_id).await?;
    if !course_allows_speed_grader(&course, &account_chain) {
        let loc = format!("{}/courses/{}/gradebook", call.origin, course.id);
        let msg = "SpeedGrader is disabled for this course";
        return crate::routes::auth::session_cookie::flash_redirect(&call.ctx, &loc, "notice", msg, true);
    }

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_grade_or_view = perm
        .ask(|p| course_grants_any(p, course.id, me, &["manage_grades", "view_all_grades"]))
        .await?;
    if !can_grade_or_view {
        return Ok(unauthorized(&call));
    }

    // a blank `assignment_id` leaves `@assignment` nil: `@assignment.moderated_grading?` raises
    let Some(raw_aid) = call.params.get("assignment_id").filter(|v| !v.trim().is_empty()) else {
        return Err(Fallback::nil_method("moderated_grading?"));
    };
    // `.find(params[:assignment_id])` casts the param like `String#to_i`
    let aid = crate::api::paginate::ruby_to_i(raw_aid);
    // outside /api, the HTML 404 page whatever the format
    let at = crate::page::error_pages::ErrorAt::new("Course", course.id, Some("grades"));
    let Some(assignment) = db::assignment_in_course(pool, course.id, aid, true).await? else {
        return Err(Fallback::not_found_at(at));
    };
    if assignment.r#type.as_deref() == Some("PeerReviewSubAssignment") {
        return Err(Fallback::not_found_at(at));
    }
    // Check platform_service_speedgrader (if enabled, Rails renders bare HTML instead of classic)
    if perm.course_flag(course.id, "platform_service_speedgrader").await? {
        return Err(Fallback("platform_service_speedgrader enabled"));
    }
    if assignment.workflow_state == "unpublished" {
        // `polymorphic_url([@context, @assignment])` names a route per class
        if assignment.r#type.as_deref().is_some_and(|t| t != "Assignment") {
            return Err(Fallback("speed_grader.json unpublished assignment"));
        }
        super::common::ensure_moderation_grader(pool, &assignment, me, call.ctx.clock.now_naive()).await?;
        let loc = format!("{}/courses/{}/assignments/{}", call.origin, course.id, assignment.id);
        let msg = "SpeedGrader is enabled only for published content.";
        return crate::routes::auth::session_cookie::flash_redirect(&call.ctx, &loc, "notice", msg, true);
    }

    // Check features / cases handed to Rails with named reasons
    if is_quiz_lti(&assignment) {
        return Err(Fallback("speed_grader.json quiz_lti"));
    }
    if db::has_external_tool_tag(pool, assignment.id).await? {
        return Err(Fallback("speed_grader.json external_tool_tag"));
    }
    let quiz = db::quiz_for_assignment(pool, assignment.id).await?;
    // Overrides only change speed_grader.json through differentiated visibility
    // (the student list and `sections_with_visibility`); due dates come from `cached_due_date`.
    let differentiated = assignment.only_visible_to_overrides.unwrap_or(false);
    let filter_sg_flag = perm
        .account_flag(course.root_account_id, "filter_speed_grader_by_student_group")
        .await?;
    if filter_speed_grader_by_student_group(&course, filter_sg_flag) {
        return Err(Fallback("speed_grader.json student_group_filter"));
    }
    if db::has_non_migrated_plagiarism_tool(pool, assignment.id).await? {
        return Err(Fallback("speed_grader.json plagiarism tool"));
    }

    // Side effect: ensure current user has a moderation_grader row on moderated assignments
    let mut mod_graders =
        super::common::ensure_moderation_grader(pool, &assignment, me, call.ctx.clock.now_naive()).await?;

    let now = call.ctx.clock.now_naive();
    let enc_key = call
        .ctx
        .app
        .encryption_keys.current()
        .as_str();

    let custom_statuses_enabled = perm.site_admin_flag("custom_gradebook_statuses").await?;
    let multiselect_filters = perm.site_admin_flag("multiselect_gradebook_filters").await?;
    let use_body_wc = perm.site_admin_flag("use_body_word_count").await?;
    let avatars_service = account_service_enabled(pool, course.account_id, "avatars").await?;
    let display_avatars = avatars_service && !grade_as_group(&assignment);

    let anon_students_asg = anonymize_students(pool, &assignment).await?;
    let post_manually = db::assignment_post_manually(pool, course.id, assignment.id).await?;
    let rubric_assoc = db::active_rubric_association_for_assignment(pool, assignment.id).await?;

    let (role, anonymize_graders, grader_comments_hidden, anon_students, is_account_admin, needs_pg, can_view_rubric_assessments) =
        perm.ask(|p| {
            let role = grading_role(p, &assignment, me);
            let anon_graders = !can_view_other_grader_identities(p, &assignment, me);
            let hide_comments = !can_view_other_grader_comments(p, &assignment, me);
            let anon_stu = anon_students_asg
                || !course_grants_any(p, course.id, me, &["manage_grades", "view_all_grades"]);
            let is_acct_admin = p
                .facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| course_account_membership_allows(p, c, UserId(me), None));
            let needs_pg = can_be_moderated_grader(p, &assignment, me, &mod_graders);
            let can_view_ra = course_grants_any(
                p,
                course.id,
                me,
                &["manage_rubrics", "view_all_grades"],
            );
            (role, anon_graders, hide_comments, anon_stu, is_acct_admin, needs_pg, can_view_ra)
        })
        .await?;

    let prov_or_mod = matches!(role, GradingRole::ProvisionalGrader | GradingRole::Moderator);
    let course_concluded = course_is_concluded(pool, &course, now).await?;

    // Gradebook settings (`show_inactive_enrollments`, `show_concluded_enrollments`, section filter)
    let viewer_rows = db::users_by_ids(pool, &[me]).await?;
    let viewer_prefs_raw = viewer_rows.first().and_then(|u| u.preferences.as_deref());
    let course_gid = global_id(pool, course.id).await?;
    let gb_settings = get_gradebook_settings(pool, me, viewer_prefs_raw, course_gid).await?;

    let show_inactive = gb_settings
        .get("show_inactive_enrollments")
        .and_then(Value::as_str)
        == Some("true");
    let show_concluded = course.workflow_state == "completed"
        || gb_settings
            .get("show_concluded_enrollments")
            .and_then(Value::as_str)
            == Some("true");

    let section_filter_ids: Option<Vec<i64>> = if multiselect_filters {
        gb_settings
            .get("filter_rows_by")
            .and_then(|v| v.get("section_ids"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| {
                        x.as_i64()
                            .or_else(|| x.as_str().and_then(|s| s.parse::<i64>().ok()))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
    } else {
        gb_settings
            .get("filter_rows_by")
            .and_then(|v| v.get("section_id"))
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .map(|id| vec![id])
    };

    // Visible student enrollments
    let visible_enrolls = visible_student_enrollments(
        pool,
        is_account_admin,
        course.id,
        me,
        show_inactive,
        show_concluded,
    )
    .await?;

    // Filtered students (by section_filter_ids if set)
    let student_ids_raw: Vec<i64> = {
        let mut set = HashSet::new();
        let mut out = Vec::new();
        for e in &visible_enrolls {
            if let Some(ref sec_ids) = section_filter_ids {
                if !sec_ids.contains(&e.course_section_id) {
                    continue;
                }
            }
            if set.insert(e.user_id) {
                out.push(e.user_id);
            }
        }
        out
    };

    // `ignore_student_visibility: true`: `student_scope.where(id: assigned_students)`
    let assigned = if differentiated { Some(db::assigned_student_ids(pool, assignment.id).await?) } else { None };
    let student_ids_raw: Vec<i64> = match &assigned {
        Some(a) => student_ids_raw.into_iter().filter(|u| a.contains(u)).collect(),
        None => student_ids_raw,
    };
    let mut students = db::users_by_ids(pool, &student_ids_raw).await?;
    // Order by sortable_name ASC NULLS LAST, id ASC (matching Postgres `User.order_by_sortable_name`)
    students.sort_by(|a, b| {
        let a_null = a.sortable_name.is_none();
        let b_null = b.sortable_name.is_none();
        a_null
            .cmp(&b_null)
            .then_with(|| {
                let sa = a.sortable_name.as_deref().unwrap_or("").to_lowercase();
                let sb = b.sortable_name.as_deref().unwrap_or("").to_lowercase();
                sa.cmp(&sb)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    // `as_json` calls `User#sortable_name`, which derives one when the column is NULL
    for u in &mut students {
        if u.sortable_name.is_none() {
            u.sortable_name = Some(super::common::sortable_name_or_derived(u.name.as_deref(), None));
        }
    }
    // Group grading: `representatives` stand in for their groups, renamed and ICU-sorted
    let group_mode = grade_as_group(&assignment);
    // `assignment.has_groups?`
    let has_groups = match assignment.group_category_id {
        Some(gc) => db::category_has_active_groups(pool, gc).await?,
        None => false,
    };
    let mut rep_for_student = Map::new();
    if group_mode && differentiated {
        return Err(Fallback("speed_grader.json differentiated group grading"));
    }
    if group_mode {
        const WHY: Fallback = Fallback("speed_grader.json group grading");
        let gc = assignment.group_category_id.ok_or(WHY)?;
        let inputs = canvas_db::submissions_rows::representative_inputs(pool, assignment.id, gc).await?;
        // `visible_students_for_speed_grader` ignores the section and group filters here
        let mut seen = HashSet::new();
        let visible: Vec<i64> =
            visible_enrolls.iter().filter(|e| seen.insert(e.user_id)).map(|e| e.user_id).collect();
        let mut state: HashMap<i64, String> = HashMap::new();
        for e in canvas_db::submissions_rows::course_enrollments(pool, course.id).await? {
            if matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                && !matches!(e.workflow_state.as_str(), "rejected" | "deleted")
            {
                if state.insert(e.user_id, e.workflow_state.clone()).is_some_and(|prev| prev != e.workflow_state) {
                    return Err(WHY);
                }
            }
        }
        let mut plagiarism = HashSet::new();
        if inputs.turnitin_enabled || inputs.vericite_enabled {
            for (uid, _, tii, _) in &inputs.submissions {
                if let Some(raw) = tii.as_deref().filter(|r| !r.trim().is_empty()) {
                    if !canvas_db::serializer_assignment_rows::parse_yaml_hash(Some(raw)).map_err(|_| WHY)?.is_empty() {
                        plagiarism.insert(*uid);
                    }
                }
            }
        }
        let user_rows: HashMap<i64, db::SgUserRow> =
            db::users_by_ids(pool, &visible).await?.into_iter().map(|u| (u.id, u)).collect();
        let names: HashMap<i64, (Option<String>, Option<String>)> = user_rows
            .iter()
            .map(|(id, u)| (*id, (u.name.clone(), u.sortable_name.clone())))
            .collect();
        let groups = super::common::pick_representatives(&inputs, &visible, &state, &names, &plagiarism)
            .ok_or(WHY)?;
        let keys: Vec<Option<String>> = groups.iter().map(|g| g.sortable_name.clone()).collect();
        if keys.iter().any(Option::is_none) {
            return Err(WHY);
        }
        let order = canvas_db::gradebook_rubrics_rows::icu_numeric_order(pool, &keys).await?;
        let mut reps = Vec::with_capacity(order.len());
        for i in order {
            let g = &groups[i];
            let mut u = user_rows.get(&g.rep).cloned().ok_or(WHY)?;
            u.name = g.name.clone();
            u.sortable_name = g.sortable_name.clone();
            u.short_name = g.name.clone();
            for o in &g.others {
                rep_for_student.insert(o.to_string(), json!(g.rep));
            }
            reps.push(u);
        }
        students = reps;
    }
    if !anon_students_asg {
        // Fake students sorted last (stable)
        let (real, fake): (Vec<_>, Vec<_>) =
            students.into_iter().partition(|u| !is_fake_student(u));
        students = real.into_iter().chain(fake).collect();
    }

    let ordered_student_ids: Vec<i64> = students.iter().map(|u| u.id).collect();
    let submissions =
        db::submissions_for_assignment_and_users(pool, assignment.id, &ordered_student_ids).await?;
    let sub_ids: Vec<i64> = submissions.iter().map(|s| s.id).collect();
    let partially_submitted_users: HashSet<i64> = if assignment.has_sub_assignments.unwrap_or(false)
    {
        db::partially_submitted_user_ids_for_sub_assignments(
            pool,
            assignment.id,
            &ordered_student_ids,
        )
        .await?
        .into_iter()
        .collect()
    } else {
        HashSet::new()
    };

    // Check for originality reports / proxy_submitter on submissions
    for s in &submissions {
        // Legacy turnitin hashes are ported (`current_originality_data`); vericite and
        // tool-lookup assignments keep Rails.
        if s.turnitin_data.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            let td = canvas_db::submissions_rows::parse_legacy_turnitin_data(s.turnitin_data.as_deref())
                .map_err(crate::api::Fallback::after_write)?;
            if !td.entries.is_empty()
                && (td.provider_vericite
                    || assignment.vericite_enabled.unwrap_or(false)
                    || !canvas_db::submissions_rows::assignment_ids_with_tool_lookups(pool, &[assignment.id])
                        .await?
                        .is_empty())
            {
                return Err(Fallback("speed_grader.json turnitin_data"));
            }
        }
    }
    // Originality reports render through `originality_data`; LTI-linked reports, unscored
    // "scored" ones, sort ties and tool-lookup or vericite assignments keep Rails.
    let reports = db::originality_reports_for_submissions(pool, &sub_ids).await?;
    if !reports.is_empty() {
        const WHY: Fallback = Fallback("speed_grader.json originality reports");
        if assignment.vericite_enabled.unwrap_or(false)
            || !canvas_db::submissions_rows::assignment_ids_with_tool_lookups(pool, &[assignment.id])
                .await?
                .is_empty()
            || reports
                .iter()
                .any(|o| o.has_lti_link || (o.workflow_state == "scored" && o.originality_score.is_none()))
        {
            return Err(WHY);
        }
        let mut seen = HashSet::new();
        if !reports
            .iter()
            .all(|o| seen.insert((o.submission_id, report_state_index(o), o.updated_at)))
        {
            return Err(WHY);
        }
    }

    // Preload versions, comments, rubric assessments, provisional grades, selections
    let versions = db::versions_for_submissions(pool, &sub_ids).await?;
    let mut versions_by_sub: HashMap<i64, Vec<&db::SgVersionRow>> = HashMap::new();
    for v in &versions {
        versions_by_sub.entry(v.versionable_id).or_default().push(v);
    }
    // `proxy_submitter&.short_name` for submissions and their versions
    let proxy_ids: Vec<i64> = submissions
        .iter()
        .filter_map(|s| s.proxy_submitter_id)
        .chain(versions.iter().filter_map(|v| {
            v.yaml
                .as_deref()
                .map(super::common::parse_yaml_object)
                .and_then(|m| m.get("proxy_submitter_id").and_then(Value::as_i64))
        }))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let proxy_names: HashMap<i64, Value> = db::users_by_ids(pool, &proxy_ids)
        .await?
        .into_iter()
        .map(|u| (u.id, json!(u.short_name.or(u.name))))
        .collect();
    let proxy_name = |id: Option<i64>| id.and_then(|i| proxy_names.get(&i).cloned()).unwrap_or(Value::Null);

    // Preload attachments across current submissions and their historical versions
    let mut all_att_ids: Vec<i64> = Vec::new();
    for s in &submissions {
        all_att_ids.extend(parse_sub_attachment_ids(s.attachment_id, s.attachment_ids.as_deref()));
    }
    for v in &versions {
        if let Some(raw) = v.yaml.as_deref() {
            let parsed = super::common::parse_yaml_object(raw);
            let vid = parsed.get("attachment_id").and_then(Value::as_i64);
            let vids = parsed.get("attachment_ids").and_then(Value::as_str);
            all_att_ids.extend(parse_sub_attachment_ids(vid, vids));
        }
    }
    let all_att_ids = unique_i64s(all_att_ids);
    let mut attachments_by_id: HashMap<i64, db::SgAttachmentRow> = HashMap::new();
    let mut sub_att_assocs: HashSet<(i64, i64)> = HashSet::new();
    let mut failed_uploads: HashSet<i64> = HashSet::new();
    let mut user_groups: HashSet<(i64, i64)> = HashSet::new();
    if !all_att_ids.is_empty() {
        let canvadocs_on = db::canvadocs_plugin_enabled(pool).await?;
        if canvadocs_on && db::canvadoc_exists_for_attachments(pool, &all_att_ids).await? {
            return Err(Fallback("speed_grader.json submission attachments canvadocs"));
        }
        let att_rows = db::attachments_by_ids(pool, &all_att_ids).await?;
        let group_ids = unique_i64s(
            att_rows
                .iter()
                .filter(|a| a.context_type.as_deref() == Some("Group"))
                .filter_map(|a| a.context_id),
        );
        attachments_by_id = map_by_id(att_rows, |a| a.id);
        sub_att_assocs = db::submission_attachment_associations(pool, &sub_ids, &all_att_ids)
            .await?
            .into_iter()
            .collect();
        failed_uploads = db::failed_upload_attachment_ids(pool, &all_att_ids)
            .await?
            .into_iter()
            .collect();
        if !group_ids.is_empty() && !ordered_student_ids.is_empty() {
            user_groups = db::user_group_memberships(pool, &ordered_student_ids, &group_ids)
                .await?
                .into_iter()
                .collect();
        }
    }

    // Classic quiz versions (`too_many_qs_versions?` & `quiz_submission_versions`)
    let qs_ids = unique_i64s(submissions.iter().filter_map(|s| s.quiz_submission_id));
    let too_many_quiz_submissions = if quiz.is_some() && !qs_ids.is_empty() {
        db::count_quiz_submission_versions_capped(pool, &qs_ids, 65).await? >= 65
    } else {
        false
    };
    let mut qs_versions_by_id: HashMap<i64, Vec<db::SgQuizVersionRow>> = HashMap::new();
    if quiz.is_some() && !too_many_quiz_submissions && !qs_ids.is_empty() {
        for qv in db::quiz_submission_versions_for_ids(pool, &qs_ids).await? {
            qs_versions_by_id.entry(qv.versionable_id).or_default().push(qv);
        }
    }

    let all_comments = db::all_comments_for_submissions(pool, &sub_ids).await?;
    let mut comments_by_sub: HashMap<i64, Vec<db::SgCommentRow>> = HashMap::new();
    for c in all_comments {
        if let Some(sid) = c.submission_id {
            comments_by_sub.entry(sid).or_default().push(c);
        }
    }

    let (current_user_ras, all_prov_ras) = if let Some(ref ra_assoc) = rubric_assoc {
        let cur = if prov_or_mod {
            db::rubric_assessments_for_association(
                pool,
                ra_assoc.id,
                "ModeratedGrading::ProvisionalGrade",
                Some(me),
            )
            .await?
        } else {
            let filter_assessor = if can_view_rubric_assessments {
                None
            } else {
                Some(me)
            };
            db::rubric_assessments_for_association(pool, ra_assoc.id, "Submission", filter_assessor)
                .await?
        };
        let all_p = if role == GradingRole::Moderator {
            db::rubric_assessments_for_association(
                pool,
                ra_assoc.id,
                "ModeratedGrading::ProvisionalGrade",
                None,
            )
            .await?
        } else {
            vec![]
        };
        (cur, all_p)
    } else {
        (vec![], vec![])
    };

    let all_pgs = if prov_or_mod {
        let raw_pgs = db::provisional_grades_for_assignment(pool, assignment.id).await?;
        match role {
            GradingRole::ProvisionalGrader if grader_comments_hidden => raw_pgs
                .into_iter()
                .filter(|pg| !pg.r#final && pg.scorer_id == me)
                .collect(),
            GradingRole::Grader => vec![],
            _ => raw_pgs,
        }
    } else {
        vec![]
    };
    let mut pgs_by_sub: HashMap<i64, Vec<&db::ProvisionalGradeRow>> = HashMap::new();
    for pg in &all_pgs {
        pgs_by_sub.entry(pg.submission_id).or_default().push(pg);
    }

    let selections_by_student: HashMap<i64, db::ModerationSelectionRow> =
        if role == GradingRole::Moderator {
            map_by_id(db::selections_for_assignment(pool, assignment.id).await?, |s| s.student_id)
        } else {
            HashMap::new()
        };

    // Collect all users needed for assessor_name / scorer_name
    let mut extra_user_ids: Vec<i64> = vec![me];
    for ra in current_user_ras.iter().chain(all_prov_ras.iter()) {
        extra_user_ids.push(ra.assessor_id);
    }
    for pg in &all_pgs {
        extra_user_ids.push(pg.scorer_id);
    }
    for list in comments_by_sub.values() {
        for c in list {
            if let Some(aid) = c.author_id {
                extra_user_ids.push(aid);
            }
        }
    }
    let extra_users = db::users_by_ids(pool, &unique_i64s(extra_user_ids)).await?;
    let mut users_by_id = map_by_id(extra_users, |u| u.id);
    for s in &students {
        users_by_id.insert(s.id, s.clone());
    }

    // Anonymous identity maps
    let anon_identities = if anon_students {
        anonymous_student_identities(pool, assignment.id).await?
    } else {
        HashMap::new()
    };
    let mut student_ids_to_anon: HashMap<i64, Option<String>> = ordered_student_ids
        .iter()
        .map(|&uid| (uid, None))
        .collect();
    for sub in &submissions {
        student_ids_to_anon.insert(sub.user_id, sub.anonymous_id.clone());
    }
    let grader_anon_map = grader_ids_to_anonymous_ids(&mod_graders);

    // Group rubric assessments by user_id (sorted: grading first, then assessor_name)
    let mut ras_by_user: HashMap<i64, Vec<&db::SgRubricAssessment>> = HashMap::new();
    for ra in &current_user_ras {
        if let Some(uid) = ra.user_id {
            ras_by_user.entry(uid).or_default().push(ra);
        }
    }
    for list in ras_by_user.values_mut() {
        list.sort_by(|a, b| {
            let ka = if a.assessment_type == "grading" { 0 } else { 1 };
            let kb = if b.assessment_type == "grading" { 0 } else { 1 };
            let na = users_by_id
                .get(&a.assessor_id)
                .and_then(|u| u.short_name.as_deref().or(u.name.as_deref()))
                .unwrap_or("Unknown User")
                .to_lowercase();
            let nb = users_by_id
                .get(&b.assessor_id)
                .and_then(|u| u.short_name.as_deref().or(u.name.as_deref()))
                .unwrap_or("Unknown User")
                .to_lowercase();
            ka.cmp(&kb).then_with(|| na.cmp(&nb))
        });
    }

    // Active course sections visible to viewer
    let all_sections = if differentiated {
        // `sections_with_visibility`: sections of `visible_students_for_speed_grader(user:)`.
        // Its memo key ([user, [:inactive], nil]) matches the student list's
        // when the gradebook includes are exactly [:inactive], and that list
        // (assigned students, section filter applied) is reused.
        let ids: Vec<i64> = if show_inactive && !show_concluded {
            students.iter().map(|u| u.id).collect()
        } else {
            let mut seen = HashSet::new();
            let candidates: Vec<i64> = visible_student_enrollments(pool, is_account_admin, course.id, me, true, false)
                .await?
                .into_iter()
                .filter(|e| seen.insert(e.user_id))
                .map(|e| e.user_id)
                .collect();
            let mut ids = Vec::new();
            for uid in candidates {
                if canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &[uid])
                    .await?
                    .contains(&assignment.id)
                {
                    ids.push(uid);
                }
            }
            ids
        };
        db::sections_with_student_enrollments(pool, course.id, &ids).await?
    } else {
        db::active_course_sections(pool, course.id).await?
    };
    let visible_sections = filter_visible_sections(
        pool,
        is_account_admin,
        course.id,
        me,
        all_sections,
    )
    .await?;

    // Enrollment types by user_id
    let mut enrollment_types_by_user: HashMap<i64, &str> = HashMap::new();
    for e in &visible_enrolls {
        enrollment_types_by_user.entry(e.user_id).or_insert(&e.r#type);
    }

    // Discussion student_entries
    let student_entries: Option<Map<String, Value>> = if assignment
        .submission_types
        .as_deref()
        .is_some_and(|st| st.contains("discussion_topic"))
    {
        let rows = db::discussion_entries_for_assignment(pool, assignment.id).await?;
        let mut grouped: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
        for (uid_opt, eid) in rows {
            if let Some(uid) = uid_opt {
                grouped.entry(uid).or_default().push(json!(eid));
            }
        }
        let mut m = Map::new();
        for (uid, list) in grouped {
            m.insert(uid.to_string(), Value::Array(list));
        }
        Some(m)
    } else {
        None
    };

    // Build top-level assignment JSON matching `assignment.as_json(include: [{context: {only: :id}}, :rubric_association], include_root: false)`
    let mut res = assignment_base_as_json(&assignment);

    // Build `context` object
    let mut ctx_obj = Map::new();
    ctx_obj.insert("id".into(), json!(course.id));
    ctx_obj.insert("concluded".into(), json!(course_concluded));
    ctx_obj.insert("rep_for_student".into(), Value::Object(rep_for_student.clone()));

    let students_json: Vec<Value> = students
        .iter()
        .map(|s| {
            let mut obj = Map::new();
            if !anon_students {
                obj.insert("name".into(), json!(s.name));
                obj.insert("id".into(), json!(s.id));
                obj.insert("sortable_name".into(), json!(s.sortable_name));
                obj.insert("uuid".into(), json!(s.uuid));
            }
            if display_avatars {
                obj.insert("avatar_path".into(), json!(avatar_path(enc_key, s.id)));
            }
            if anon_students {
                obj.insert(
                    "anonymous_id".into(),
                    json!(student_ids_to_anon.get(&s.id).cloned().flatten()),
                );
                let (aname, apos) = anon_identities
                    .get(&s.id)
                    .map(|(n, p, _)| (json!(n), json!(p)))
                    .unwrap_or((Value::Null, Value::Null));
                obj.insert("anonymous_name".into(), aname);
                obj.insert("anonymous_name_position".into(), apos);
            }
            if prov_or_mod {
                obj.insert("needs_provisional_grade".into(), json!(needs_pg));
            }
            let stu_ras = ras_by_user.get(&s.id).map(Vec::as_slice).unwrap_or(&[]);
            obj.insert(
                "rubric_assessments".into(),
                Value::Array(sg_rubric_assessments_json(
                    stu_ras,
                    me,
                    anonymize_graders,
                    anon_students,
                    grader_comments_hidden,
                    &student_ids_to_anon,
                    &grader_anon_map,
                    &users_by_id,
                )),
            );
            obj.insert("fake_student".into(), json!(is_fake_student(s)));
            Value::Object(obj)
        })
        .collect();
    ctx_obj.insert("students".into(), Value::Array(students_json));

    let sections_json: Vec<Value> = visible_sections
        .iter()
        .map(|sec| json!({ "id": sec.id, "name": sec.name }))
        .collect();
    ctx_obj.insert("active_course_sections".into(), Value::Array(sections_json));

    let enrolls_json: Vec<Value> = visible_enrolls
        .iter()
        .map(|e| {
            let mut m = Map::new();
            m.insert("course_section_id".into(), json!(e.course_section_id));
            m.insert("workflow_state".into(), json!(e.workflow_state));
            if anon_students {
                m.insert(
                    "anonymous_id".into(),
                    json!(student_ids_to_anon.get(&e.user_id).cloned().flatten()),
                );
            } else {
                m.insert("user_id".into(), json!(e.user_id));
            }
            Value::Object(m)
        })
        .collect();
    ctx_obj.insert("enrollments".into(), Value::Array(enrolls_json));
    ctx_obj.insert(
        "quiz".into(),
        quiz.as_ref().map_or(Value::Null, |q| {
            json!({ "anonymous_submissions": q.anonymous_submissions.unwrap_or(false) })
        }),
    );

    res.insert("context".into(), Value::Object(ctx_obj));

    if let Some(ref ra_assoc) = rubric_assoc {
        res.insert("rubric_association".into(), rubric_association_as_json(ra_assoc));
    }

    res.insert("anonymize_students".into(), json!(anon_students_asg));
    res.insert("anonymous_participants".into(), json!(anonymous_participants(&assignment)));
    res.insert("anonymize_graders".into(), json!(anonymize_graders));
    res.insert("post_manually".into(), json!(post_manually));
    res.insert("too_many_quiz_submissions".into(), json!(too_many_quiz_submissions));
    if let Some(entries_map) = student_entries {
        res.insert("student_entries".into(), Value::Object(entries_map));
    }

    let include_att_viewed_at = !anon_students_asg || is_account_admin;

    // Build `submissions` array
    let submissions_json: Vec<Value> = perm
        .ask(|p| {
            submissions
                .iter()
                .map(|sub| {
                    let mut obj = submission_base_json(
                        sub,
                        &assignment,
                        anon_students,
                        custom_statuses_enabled,
                        now,
                        use_body_wc,
                    );
                    // `submission_history` ran `originality_data`, which adds
                    // `view_report_url` to the legacy hashes in place.
                    if let Some(Value::Object(td)) = obj.get_mut("turnitin_data") {
                        let (merged, data_keys) =
                            current_originality_data(sub, &assignment, anon_students_asg, &reports);
                        td.extend(merged.into_iter().filter(|(k, _)| !data_keys.contains(k)));
                    }

                    // `submission_history` & collected versioned attachments for moderator crocodoc_urls
                    let mut sub_history_att_ids: Vec<i64> = Vec::new();
                    let history = if let (Some(q), Some(qsid)) = (quiz.as_ref(), sub.quiz_submission_id) {
                        if !too_many_quiz_submissions {
                            let qvs = qs_versions_by_id
                                .get(&qsid)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            build_quiz_submission_history(sub, q, qvs)
                        } else {
                            let sub_versions =
                                versions_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                            build_submission_history(
                                sub,
                                sub_versions,
                                &assignment,
                                anon_students,
                                anon_students_asg,
                                custom_statuses_enabled,
                                now,
                                use_body_wc,
                                include_att_viewed_at,
                                &attachments_by_id,
                                &failed_uploads,
                                &user_groups,
                                &mut sub_history_att_ids,
                                &reports,
                            )
                        }
                    } else {
                        let sub_versions =
                            versions_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                        build_submission_history(
                            sub,
                            sub_versions,
                            &assignment,
                            anon_students,
                            anon_students_asg,
                            custom_statuses_enabled,
                            now,
                            use_body_wc,
                            include_att_viewed_at,
                            &attachments_by_id,
                            &failed_uploads,
                            &user_groups,
                            &mut sub_history_att_ids,
                            &reports,
                        )
                    };
                    let mut history = history;
                    for e in &mut history {
                        if let Some(Value::Object(inner)) = e.get_mut("submission") {
                            if let Some(id) = inner.get("proxy_submitter_id").and_then(Value::as_i64) {
                                inner.insert("proxy_submitter".into(), proxy_name(Some(id)));
                            }
                        }
                    }
                    obj.insert("submission_history".into(), Value::Array(history));

                    let (late, seconds_late, missing, lp_status) =
                        submission_tardiness(sub, &assignment, now);
                    // `Submission#word_count`: the body's, else the versioned attachments' sum
                    let wc = {
                        let mut unused = Vec::new();
                        let vatts = sg_versioned_attachments_json(
                            sub,
                            &assignment,
                            now,
                            include_att_viewed_at,
                            &attachments_by_id,
                            &failed_uploads,
                            &user_groups,
                            &mut unused,
                        );
                        word_count_with_attachments(submission_word_count(sub, use_body_wc), &vatts)
                    };

                    obj.insert("late".into(), json!(late));
                    obj.insert("external_tool_url".into(), Value::Null);
                    obj.insert(
                        "entered_score".into(),
                        entered_score(sub).map_or(Value::Null, json_f64),
                    );
                    obj.insert("entered_grade".into(), json!(entered_grade(sub)));
                    obj.insert("seconds_late".into(), json!(seconds_late));
                    obj.insert("missing".into(), json!(missing));
                    obj.insert("late_policy_status".into(), json!(lp_status));
                    obj.insert("word_count".into(), json!(wc));
                    obj.insert(
                        "partially_submitted?".into(),
                        json!(partially_submitted_users.contains(&sub.user_id)),
                    );
                    obj.insert(
                        "from_enrollment_type".into(),
                        json!(enrollment_types_by_user.get(&sub.user_id).copied()),
                    );

                    // Merge viewer's provisional grade (or NullProvisionalGrade)
                    if prov_or_mod {
                        let sub_pgs = pgs_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                        let own_pg = sub_pgs
                            .iter()
                            .copied()
                            .find(|pg| !pg.r#final && pg.scorer_id == me);
                        let pg_patch = sg_provisional_grade_patch(
                            own_pg,
                            sub,
                            me,
                            anonymize_graders,
                            &grader_anon_map,
                            &users_by_id,
                        );
                        for (k, v) in pg_patch {
                            obj.insert(k, v);
                        }
                    }

                    // Visible submission comments (filtered + anonymized)
                    let raw_comments = comments_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                    // `all_submission_comments_for_groups` when grading as a group with groups
                    let group_comments: Vec<db::SgCommentRow>;
                    let shown = if group_mode && has_groups {
                        group_comments =
                            raw_comments.iter().filter(|c| c.group_comment_id.is_some()).cloned().collect();
                        group_comments.as_slice()
                    } else {
                        raw_comments
                    };
                    let visible = filter_visible_comments(p, &assignment, sub, shown, me);
                    let comments_json = sg_comments_json(
                        p,
                        &assignment,
                        &visible,
                        me,
                        avatars_service,
                        anon_students_asg,
                        enc_key,
                        &student_ids_to_anon,
                        &grader_anon_map,
                    );
                    obj.insert("submission_comments".into(), Value::Array(comments_json));

                    let has_postable = raw_comments.iter().any(|c| c.hidden && !c.draft);
                    obj.insert("has_postable_comments".into(), json!(has_postable));
                    obj.insert("proxy_submitter".into(), proxy_name(sub.proxy_submitter_id));
                    obj.insert("proxy_submitter_id".into(), json!(sub.proxy_submitter_id));
                    let sub_atts: Vec<Value> =
                        parse_sub_attachment_ids(sub.attachment_id, sub.attachment_ids.as_deref())
                            .into_iter()
                            .filter(|&aid| sub_att_assocs.contains(&(sub.id, aid)))
                            .filter_map(|aid| attachments_by_id.get(&aid))
                            .map(|att| sg_short_attachment_json(att, now))
                            .collect();
                    obj.insert("attachments".into(), Value::Array(sub_atts));

                    // Provisional grades list (when moderator or provisional grader with >1 or other's pg)
                    if prov_or_mod {
                        let sub_pgs = pgs_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                        let skip_list = sub_pgs.is_empty()
                            || (sub_pgs.len() == 1 && sub_pgs[0].scorer_id == me);
                        if !skip_list {
                            let selection = selections_by_student.get(&sub.user_id);
                            let mut pg_arr: Vec<Value> = Vec::new();
                            for &pg in sub_pgs {
                                let mut pg_obj = sg_provisional_grade_patch(
                                    Some(pg),
                                    sub,
                                    me,
                                    anonymize_graders,
                                    &grader_anon_map,
                                    &users_by_id,
                                );
                                let pg_ras: Vec<&db::SgRubricAssessment> = all_prov_ras
                                    .iter()
                                    .filter(|ra| ra.artifact_id == pg.id)
                                    .collect();
                                pg_obj.insert(
                                    "rubric_assessments".into(),
                                    Value::Array(sg_rubric_assessments_json(
                                        &pg_ras,
                                        me,
                                        anonymize_graders,
                                        anon_students,
                                        grader_comments_hidden,
                                        &student_ids_to_anon,
                                        &grader_anon_map,
                                        &users_by_id,
                                    )),
                                );
                                let selected = selection.is_some_and(|sel| {
                                    sel.selected_provisional_grade_id == Some(pg.id)
                                });
                                pg_obj.insert("selected".into(), json!(selected));
                                let crocodoc_urls: Vec<Value> = if role == GradingRole::Moderator {
                                    sub_history_att_ids
                                        .iter()
                                        .map(|&aid| {
                                            json!({
                                                "attachment_id": aid,
                                                "canvadoc_url": false,
                                            })
                                        })
                                        .collect()
                                } else {
                                    vec![]
                                };
                                pg_obj.insert("crocodoc_urls".into(), Value::Array(crocodoc_urls));
                                pg_obj.insert(
                                    "readonly".into(),
                                    json!(!pg.r#final && pg.scorer_id != me),
                                );
                                if pg.r#final {
                                    obj.insert("final_provisional_grade".into(), Value::Object(pg_obj));
                                } else {
                                    pg_arr.push(Value::Object(pg_obj));
                                }
                            }
                            obj.insert("provisional_grades".into(), Value::Array(pg_arr));
                        }
                    }

                    Value::Object(obj)
                })
                .collect()
        })
        .await?;

    res.insert("submissions".into(), Value::Array(submissions_json));
    res.insert("GROUP_GRADING_MODE".into(), json!(group_mode));
    res.insert("HAS_GROUPS".into(), json!(has_groups));
    res.insert("quiz_lti".into(), json!(false));

    let mut val = Value::Object(res);
    crate::page::stringify_ids(&mut val);
    Ok(call.json(val))
}

// ============================================================================
// Helpers for `SpeedGrader::Assignment#json`
// ============================================================================

pub(crate) fn avatar_path(encryption_key: &str, user_id: i64) -> String {
    if user_id == 0 {
        return "/images/users/0".to_string();
    }
    let id_str = user_id.to_string();
    let sig = hmac_sha1_hex_10(encryption_key.as_bytes(), id_str.as_bytes());
    format!("/images/users/{id_str}-{sig}")
}

fn hmac_sha1_hex_10(key: &[u8], data: &[u8]) -> String {
    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                    _ => (b ^ c ^ d, 0xca62c1d6),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for i in 0..5 {
            out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
        }
        out
    }
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha1(&inner);
    let mut outer = Vec::with_capacity(84);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    let digest = sha1(&outer);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..10].to_string()
}

fn is_fake_student(u: &db::SgUserRow) -> bool {
    let s = Settings::parse(u.preferences.as_deref());
    s.truthy("fake_student")
}

async fn course_is_concluded(
    pool: &canvas_db::PgPool,
    c: &db::SgCourse,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    if c.workflow_state == "completed" {
        return Ok(true);
    }
    let end = if c.restrict_enrollments_to_course_dates.unwrap_or(false) && c.conclude_at.is_some()
    {
        c.conclude_at
    } else if let Some(tid) = c.enrollment_term_id {
        db::term_end_at(pool, tid).await?
    } else {
        None
    };
    Ok(end.is_some_and(|e| e < now))
}

async fn filter_visible_sections(
    pool: &canvas_db::PgPool,
    is_account_admin: bool,
    course_id: i64,
    viewer_id: i64,
    sections: Vec<db::SgSectionRow>,
) -> Result<Vec<db::SgSectionRow>, Fallback> {
    if is_account_admin {
        return Ok(sections);
    }
    let viewer_enrolls = db::user_course_enrollments(pool, course_id, viewer_id).await?;
    let active_enrolls: Vec<&db::SgEnrollmentRow> = viewer_enrolls
        .iter()
        .filter(|e| !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive"))
        .collect();
    if active_enrolls.is_empty() {
        return Ok(vec![]);
    }
    let all_limited = active_enrolls
        .iter()
        .all(|e| e.limit_privileges_to_course_section.unwrap_or(false));
    if !all_limited {
        return Ok(sections);
    }
    let allowed: HashSet<i64> = active_enrolls.iter().map(|e| e.course_section_id).collect();
    Ok(sections
        .into_iter()
        .filter(|s| allowed.contains(&s.id))
        .collect())
}

fn decode_yaml_or(raw: Option<&str>, default: Value) -> Value {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return default;
    };
    yaml::decode(s).map(|y| yaml_to_json(&y)).unwrap_or(default)
}

fn default_turnitin_settings() -> Value {
    json!({
        "originality_report_visibility": "immediate",
        "s_paper_check": "1",
        "internet_check": "1",
        "journal_check": "1",
        "exclude_biblio": "1",
        "exclude_quoted": "1",
        "exclude_type": "0",
        "exclude_value": "",
        "submit_papers_to": "1",
    })
}

pub(crate) fn assignment_base_as_json(a: &db::SgAssignment) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(a.id));
    m.insert("title".into(), json!(a.title));
    m.insert("description".into(), json!(a.description));
    m.insert("due_at".into(), opt_time(a.due_at));
    m.insert("unlock_at".into(), opt_time(a.unlock_at));
    m.insert("lock_at".into(), opt_time(a.lock_at));
    m.insert("points_possible".into(), a.points_possible.map_or(Value::Null, json_f64));
    m.insert("min_score".into(), a.min_score.map_or(Value::Null, json_f64));
    m.insert("max_score".into(), a.max_score.map_or(Value::Null, json_f64));
    m.insert("mastery_score".into(), a.mastery_score.map_or(Value::Null, json_f64));
    m.insert("grading_type".into(), json!(a.grading_type));
    m.insert("submission_types".into(), json!(a.submission_types));
    m.insert("workflow_state".into(), json!(a.workflow_state));
    m.insert("context_id".into(), json!(a.context_id));
    m.insert("context_type".into(), json!(a.context_type));
    m.insert("assignment_group_id".into(), json!(a.assignment_group_id));
    m.insert("grading_standard_id".into(), json!(a.grading_standard_id));
    m.insert("created_at".into(), opt_time(a.created_at));
    m.insert("updated_at".into(), opt_time(a.updated_at));
    m.insert("submissions_downloads".into(), json!(a.submissions_downloads));
    m.insert("peer_review_count".into(), json!(a.peer_review_count));
    m.insert("peer_reviews_due_at".into(), opt_time(a.peer_reviews_due_at));
    m.insert("peer_reviews_assigned".into(), json!(a.peer_reviews_assigned));
    m.insert("peer_reviews".into(), json!(a.peer_reviews));
    m.insert("automatic_peer_reviews".into(), json!(a.automatic_peer_reviews));
    m.insert("all_day".into(), json!(a.all_day));
    m.insert(
        "all_day_date".into(),
        a.all_day_date
            .map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string())),
    );
    m.insert("could_be_locked".into(), json!(a.could_be_locked));
    m.insert("cloned_item_id".into(), json!(a.cloned_item_id));
    m.insert("position".into(), json!(a.position));
    m.insert("migration_id".into(), json!(a.migration_id));
    m.insert("grade_group_students_individually".into(), json!(a.grade_group_students_individually));
    m.insert("anonymous_peer_reviews".into(), json!(a.anonymous_peer_reviews));
    m.insert(
        "time_zone_edited".into(),
        json!(a.time_zone_edited.as_deref().unwrap_or("")),
    );
    m.insert("turnitin_enabled".into(), json!(a.turnitin_enabled));
    m.insert(
        "allowed_extensions".into(),
        decode_yaml_or(a.allowed_extensions.as_deref(), Value::Array(vec![])),
    );
    let ts_val = match a.turnitin_settings.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => decode_yaml_or(Some(raw), default_turnitin_settings()),
        None => default_turnitin_settings(),
    };
    m.insert("turnitin_settings".into(), ts_val);
    m.insert("muted".into(), json!(a.muted));
    m.insert("group_category_id".into(), json!(a.group_category_id));
    m.insert("freeze_on_copy".into(), json!(a.freeze_on_copy));
    m.insert("copied".into(), json!(a.copied));
    m.insert("only_visible_to_overrides".into(), json!(a.only_visible_to_overrides));
    m.insert("post_to_sis".into(), json!(a.post_to_sis));
    m.insert("integration_id".into(), json!(a.integration_id));
    m.insert(
        "integration_data".into(),
        decode_yaml_or(a.integration_data.as_deref(), Value::Object(Map::new())),
    );
    m.insert("turnitin_id".into(), json!(a.turnitin_id));
    m.insert("moderated_grading".into(), json!(a.moderated_grading));
    m.insert("grades_published_at".into(), opt_time(a.grades_published_at));
    m.insert("omit_from_final_grade".into(), json!(a.omit_from_final_grade));
    m.insert("vericite_enabled".into(), json!(a.vericite_enabled));
    m.insert("intra_group_peer_reviews".into(), json!(a.intra_group_peer_reviews));
    m.insert("lti_context_id".into(), json!(a.lti_context_id));
    m.insert("anonymous_instructor_annotations".into(), json!(a.anonymous_instructor_annotations));
    m.insert("duplicate_of_id".into(), json!(a.duplicate_of_id));
    m.insert("anonymous_grading".into(), json!(a.anonymous_grading));
    m.insert("graders_anonymous_to_graders".into(), json!(a.graders_anonymous_to_graders));
    m.insert("grader_count".into(), json!(a.grader_count));
    m.insert("grader_comments_visible_to_graders".into(), json!(a.grader_comments_visible_to_graders));
    m.insert("grader_section_id".into(), json!(a.grader_section_id));
    m.insert("final_grader_id".into(), json!(a.final_grader_id));
    m.insert("grader_names_visible_to_final_grader".into(), json!(a.grader_names_visible_to_final_grader));
    m.insert("duplication_started_at".into(), opt_time(a.duplication_started_at));
    m.insert("importing_started_at".into(), opt_time(a.importing_started_at));
    m.insert("allowed_attempts".into(), json!(a.allowed_attempts));
    m.insert("root_account_id".into(), json!(a.root_account_id));
    m.insert("sis_source_id".into(), json!(a.sis_source_id));
    m.insert("migrate_from_id".into(), json!(a.migrate_from_id));
    let settings_val = a
        .settings
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    m.insert("settings".into(), settings_val);
    m.insert("annotatable_attachment_id".into(), json!(a.annotatable_attachment_id));
    m.insert("important_dates".into(), json!(a.important_dates));
    m.insert("hide_in_gradebook".into(), json!(a.hide_in_gradebook));
    m.insert(
        "ab_guid".into(),
        Value::Array(
            a.ab_guid
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|s| Value::String(s.clone()))
                .collect(),
        ),
    );
    m.insert("parent_assignment_id".into(), json!(a.parent_assignment_id));
    m.insert("sub_assignment_tag".into(), json!(a.sub_assignment_tag));
    m.insert("has_sub_assignments".into(), json!(a.has_sub_assignments));
    m.insert("rubric_self_assessment_enabled".into(), json!(a.rubric_self_assessment_enabled));
    m.insert("suppress_assignment".into(), json!(a.suppress_assignment));
    m.insert("peer_review_submission_required".into(), json!(a.peer_review_submission_required));
    m.insert("peer_review_across_sections".into(), json!(a.peer_review_across_sections));
    m.insert("lti_resource_link_custom_params".into(), Value::Null);
    m.insert("lti_resource_link_lookup_uuid".into(), Value::Null);
    m.insert("lti_resource_link_url".into(), Value::Null);
    m.insert("lti_resource_link_title".into(), Value::Null);
    m.insert("line_item_resource_id".into(), Value::Null);
    m.insert("line_item_tag".into(), Value::Null);
    m
}

pub(crate) fn rubric_association_as_json(ra: &db::SgRubricAssociation) -> Value {
    let summary_data = ra
        .summary_data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    json!({
        "id": ra.id,
        "rubric_id": ra.rubric_id,
        "association_id": ra.association_id,
        "association_type": ra.association_type,
        "use_for_grading": ra.use_for_grading,
        "created_at": opt_time(ra.created_at),
        "updated_at": opt_time(ra.updated_at),
        "title": ra.title,
        "summary_data": summary_data,
        "purpose": ra.purpose,
        "url": ra.url,
        "context_id": ra.context_id,
        "context_type": ra.context_type,
        "hide_score_total": ra.hide_score_total,
        "bookmarked": ra.bookmarked,
        "context_code": ra.context_code,
        "hide_points": ra.hide_points,
        "hide_outcome_results": ra.hide_outcome_results,
        "root_account_id": ra.root_account_id,
        "workflow_state": ra.workflow_state,
    })
}

fn submission_base_json(
    sub: &db::SgSubmission,
    _a: &db::SgAssignment,
    anon_students: bool,
    custom_statuses_enabled: bool,
    _now: NaiveDateTime,
    _use_body_wc: bool,
) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id));
    let effective_submitted_at = if sub.submission_type.is_some() {
        sub.submitted_at.or(sub.updated_at)
    } else {
        None
    };
    m.insert("submitted_at".into(), opt_time(effective_submitted_at));
    m.insert("workflow_state".into(), json!(sub.workflow_state));
    m.insert("grade".into(), json!(sub.grade));
    m.insert(
        "grade_matches_current_submission".into(),
        json!(sub.grade_matches_current_submission),
    );
    m.insert("graded_at".into(), opt_time(sub.graded_at));
    m.insert(
        "turnitin_data".into(),
        decode_yaml_or(sub.turnitin_data.as_deref(), Value::Object(Map::new())),
    );
    m.insert("submission_type".into(), json!(sub.submission_type));
    m.insert("score".into(), sub.score.map_or(Value::Null, json_f64));
    m.insert(
        "points_deducted".into(),
        sub.points_deducted.map_or(Value::Null, json_f64),
    );
    m.insert("assignment_id".into(), json!(sub.assignment_id));
    m.insert("grading_period_id".into(), json!(sub.grading_period_id));
    m.insert("excused".into(), json!(sub.excused));
    m.insert("updated_at".into(), opt_time(sub.updated_at));
    m.insert("attempt".into(), json!(sub.attempt));
    m.insert("posted_at".into(), opt_time(sub.posted_at));
    m.insert("resource_link_lookup_uuid".into(), json!(sub.resource_link_lookup_uuid));
    m.insert("redo_request".into(), json!(sub.redo_request.unwrap_or(false)));
    m.insert("cached_due_date".into(), opt_time(sub.cached_due_date));
    m.insert("sticker".into(), json!(sub.sticker));
    if anon_students {
        m.insert("anonymous_id".into(), json!(sub.anonymous_id));
    } else {
        m.insert("user_id".into(), json!(sub.user_id));
    }
    if custom_statuses_enabled {
        m.insert("custom_grade_status_id".into(), json!(sub.custom_grade_status_id));
    }
    m
}

fn parse_sub_attachment_ids(att_id: Option<i64>, att_ids: Option<&str>) -> Vec<i64> {
    let mut out = Vec::new();
    if let Some(raw) = att_ids {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(id) = trimmed.parse::<i64>() {
                if id != 0 && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    if let Some(id) = att_id {
        if id != 0 && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn att_currently_locked(att: &db::SgAttachmentRow, now: NaiveDateTime) -> bool {
    att.locked.unwrap_or(false)
        || att.lock_at.is_some_and(|t| now > t)
        || att.unlock_at.is_some_and(|t| now < t)
        || att.file_state.as_deref() == Some("hidden")
}

fn sg_short_attachment_json(att: &db::SgAttachmentRow, now: NaiveDateTime) -> Value {
    let mc = canvas_serializers::attachment::mime_class(att.content_type.as_deref());
    json!({
        "attachment": {
            "id": att.id,
            "mime_class": mc,
            "currently_locked": att_currently_locked(att, now),
        }
    })
}

fn sg_versioned_attachments_json(
    vsub: &db::SgSubmission,
    a: &db::SgAssignment,
    now: NaiveDateTime,
    include_viewed_at: bool,
    attachments_by_id: &HashMap<i64, db::SgAttachmentRow>,
    failed_uploads: &HashSet<i64>,
    user_groups: &HashSet<(i64, i64)>,
    collected_att_ids: &mut Vec<i64>,
) -> Vec<Value> {
    let ids = parse_sub_attachment_ids(vsub.attachment_id, vsub.attachment_ids.as_deref());
    let mut out = Vec::new();
    for aid in ids {
        let Some(att) = attachments_by_id.get(&aid) else {
            continue;
        };
        let allowed = match att.context_type.as_deref() {
            Some("User") => att.context_id == Some(vsub.user_id) || att.user_id == Some(vsub.user_id),
            Some("Group") => {
                att.context_id.is_some_and(|gid| {
                    vsub.group_id == Some(gid) || user_groups.contains(&(vsub.user_id, gid))
                })
            }
            Some("Assignment") => {
                att.context_id == Some(a.id)
                    && att.file_state.as_deref().unwrap_or("available") == "available"
            }
            _ => false,
        };
        if !allowed {
            continue;
        }
        collected_att_ids.push(att.id);
        let mc = canvas_serializers::attachment::mime_class(att.content_type.as_deref());
        let upload_status = if failed_uploads.contains(&att.id) {
            "failed"
        } else {
            "success"
        };
        let mut m = Map::new();
        m.insert("id".into(), json!(att.id));
        m.insert("content_type".into(), json!(att.content_type));
        m.insert("context_id".into(), json!(att.context_id));
        m.insert("context_type".into(), json!(att.context_type));
        m.insert("display_name".into(), json!(att.display_name));
        m.insert("filename".into(), json!(att.filename));
        m.insert("size".into(), json!(att.size));
        m.insert("workflow_state".into(), json!(att.workflow_state));
        if include_viewed_at {
            m.insert("viewed_at".into(), opt_time(att.viewed_at));
        }
        m.insert("mime_class".into(), json!(mc));
        m.insert("currently_locked".into(), json!(att_currently_locked(att, now)));
        m.insert(
            "view_inline_ping_url".into(),
            json!(format!("/assignments/{}/files/{}/inline_view", a.id, att.id)),
        );
        m.insert("canvadoc_url".into(), Value::Null);
        m.insert("upload_status".into(), json!(upload_status));
        m.insert("word_count".into(), json!(att.word_count));
        out.push(json!({ "attachment": Value::Object(m) }));
    }
    out
}

fn build_quiz_submission_history(
    sub: &db::SgSubmission,
    quiz: &db::SgQuizRow,
    qs_versions: &[db::SgQuizVersionRow],
) -> Vec<Value> {
    let mut out = Vec::with_capacity(qs_versions.len());
    for v in qs_versions {
        let parsed = v
            .yaml
            .as_deref()
            .map(super::common::parse_yaml_object)
            .unwrap_or_default();
        let grade = parsed.get("score").cloned().unwrap_or(Value::Null);
        let finished_at = parsed.get("finished_at").and_then(parse_version_time);
        let late = if let Some(lp) = sub.late_policy_status.as_deref().filter(|s| !s.is_empty()) {
            lp == "late"
        } else if let (Some(fin), Some(due)) = (finished_at, sub.cached_due_date.or(quiz.due_at)) {
            (fin - chrono::TimeDelta::seconds(60)) > due
        } else {
            false
        };
        out.push(json!({
            "submission": {
                "grade": grade,
                "id": sub.id,
                "show_grade_in_dropdown": true,
                "submitted_at": opt_time(finished_at),
                "late": late,
                "version": v.number,
            }
        }));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_submission_history(
    sub: &db::SgSubmission,
    versions: &[&db::SgVersionRow],
    a: &db::SgAssignment,
    anon_students: bool,
    anon_students_asg: bool,
    custom_statuses_enabled: bool,
    now: NaiveDateTime,
    use_body_wc: bool,
    include_att_viewed_at: bool,
    attachments_by_id: &HashMap<i64, db::SgAttachmentRow>,
    failed_uploads: &HashSet<i64>,
    user_groups: &HashSet<(i64, i64)>,
    collected_att_ids: &mut Vec<i64>,
    reports: &[db::SgOriginalityRow],
) -> Vec<Value> {
    if versions.is_empty() {
        let mut inner = submission_base_json(
            sub,
            a,
            anon_students,
            custom_statuses_enabled,
            now,
            use_body_wc,
        );
        let (late, _, missing, lp_status) = submission_tardiness(sub, a, now);
        let wc = submission_word_count(sub, use_body_wc);
        let vatts = sg_versioned_attachments_json(
            sub,
            a,
            now,
            include_att_viewed_at,
            attachments_by_id,
            failed_uploads,
            user_groups,
            collected_att_ids,
        );
        // `[self]`: the raw hash `merge!`d with `originality_data`
        if let Some(Value::Object(td)) = inner.get_mut("turnitin_data") {
            td.extend(current_originality_data(sub, a, anon_students_asg, reports).0);
        }
        let wc = word_count_with_attachments(wc, &vatts);
        inner.insert("versioned_attachments".into(), Value::Array(vatts));
        inner.insert("late".into(), json!(late));
        inner.insert("missing".into(), json!(missing));
        inner.insert("external_tool_url".into(), Value::Null);
        inner.insert("late_policy_status".into(), json!(lp_status));
        inner.insert("word_count".into(), json!(wc));
        let own = reports_for_display(sub, reports);
        inner.insert("has_originality_report".into(), json!(!own.is_empty()));
        inner.insert("has_plagiarism_tool".into(), json!(false));
        inner.insert("has_originality_score".into(), json!(own.iter().any(|o| o.originality_score.is_some())));
        inner.insert("proxy_submitter".into(), Value::Null);
        inner.insert("proxy_submitter_id".into(), json!(sub.proxy_submitter_id));
        return vec![json!({ "submission": Value::Object(inner) })];
    }

    // Match `Submission#submission_history`: iterate versions newest-first,
    // deduplicating by `submitted_at.to_i`, falling back to first version if none
    // have `submitted_at`, then sort ascending by `submitted_at` (nil first).
    let parse_ver = |ver: &db::SgVersionRow| -> db::SgSubmission {
        let parsed = ver
            .yaml
            .as_deref()
            .map(super::common::parse_yaml_object)
            .unwrap_or_default();

        let mut vsub = sub.clone();
        vsub.submitted_at = parsed.get("submitted_at").and_then(parse_version_time);
        vsub.workflow_state = parsed
            .get("workflow_state")
            .and_then(Value::as_str)
            .unwrap_or("unsubmitted")
            .to_string();
        vsub.grade = parsed.get("grade").and_then(Value::as_str).map(str::to_string);
        vsub.grade_matches_current_submission = parsed
            .get("grade_matches_current_submission")
            .and_then(Value::as_bool);
        vsub.graded_at = parsed.get("graded_at").and_then(parse_version_time);
        vsub.submission_type = parsed
            .get("submission_type")
            .and_then(Value::as_str)
            .map(str::to_string);
        vsub.score = parsed.get("score").and_then(Value::as_f64);
        // a decimal column: YAML holds a BigDecimal dump such as `9:0.0`
        vsub.points_deducted = parsed.get("points_deducted").and_then(|v| {
            v.as_f64().or_else(|| {
                v.as_str()
                    .map(|s| s.split_once(':').map_or(s, |(_, n)| n))
                    .and_then(|n| n.parse::<f64>().ok())
            })
        });
        vsub.excused = parsed.get("excused").and_then(Value::as_bool);
        if let Some(t) = parsed.get("updated_at").and_then(parse_version_time) {
            vsub.updated_at = Some(t);
        }
        vsub.attempt = parsed.get("attempt").and_then(Value::as_i64).map(|n| n as i32);
        vsub.proxy_submitter_id = parsed.get("proxy_submitter_id").and_then(Value::as_i64);
        vsub.posted_at = parsed.get("posted_at").and_then(parse_version_time);
        vsub.body = parsed.get("body").and_then(Value::as_str).map(str::to_string);
        vsub.body_word_count = parsed
            .get("body_word_count")
            .and_then(Value::as_i64)
            .map(|n| n as i32);
        vsub.attachment_id = parsed.get("attachment_id").and_then(Value::as_i64);
        vsub.attachment_ids = parsed
            .get("attachment_ids")
            .and_then(Value::as_str)
            .map(str::to_string);
        vsub.late_policy_status = parsed
            .get("late_policy_status")
            .and_then(Value::as_str)
            .map(str::to_string);
        // Submission's `on_load` gives every version the current `cached_due_date`.
        if let Some(v) = parsed.get("anonymous_id").and_then(Value::as_str) {
            vsub.anonymous_id = Some(v.to_string());
        }
        if anon_students_asg
            && vsub
                .anonymous_id
                .as_deref()
                .is_none_or(|s| s.is_empty())
        {
            vsub.anonymous_id = sub.anonymous_id.clone();
        }
        vsub
    };

    let mut seen_submitted_ats: HashSet<i64> = HashSet::new();
    let mut selected: Vec<db::SgSubmission> = Vec::new();
    for ver in versions.iter().rev() {
        let vsub = parse_ver(ver);
        if let Some(ts) = vsub.submitted_at.map(|t| t.and_utc().timestamp()) {
            if seen_submitted_ats.insert(ts) {
                selected.push(vsub);
            }
        }
    }
    if selected.is_empty() {
        selected.push(parse_ver(versions[0]));
    }
    selected.sort_by_key(|v| v.submitted_at);

    selected
        .into_iter()
        .map(|vsub| {
            let mut inner = submission_base_json(
                &vsub,
                a,
                anon_students,
                custom_statuses_enabled,
                now,
                use_body_wc,
            );
            let (late, _, missing, lp_status) = submission_tardiness(&vsub, a, now);
            let wc = submission_word_count(&vsub, use_body_wc);
            let vatts = sg_versioned_attachments_json(
                &vsub,
                a,
                now,
                include_att_viewed_at,
                attachments_by_id,
                failed_uploads,
                user_groups,
                collected_att_ids,
            );
            // `submission_history` sets each version model's `turnitin_data` to the
            // current `originality_data`.
            // `.merge!(version.originality_data)`: the version's own reports on top
            let mut td = current_originality_data(sub, a, anon_students_asg, reports).0;
            td.extend(report_data(&vsub, a, anon_students_asg, reports));
            inner.insert("turnitin_data".into(), Value::Object(td));
            let wc = word_count_with_attachments(wc, &vatts);
            inner.insert("versioned_attachments".into(), Value::Array(vatts));
            inner.insert("late".into(), json!(late));
            inner.insert("missing".into(), json!(missing));
            inner.insert("external_tool_url".into(), Value::Null);
            inner.insert("late_policy_status".into(), json!(lp_status));
            inner.insert("word_count".into(), json!(wc));
            let own = reports_for_display(&vsub, reports);
            inner.insert("has_originality_report".into(), json!(!own.is_empty()));
            inner.insert("has_plagiarism_tool".into(), json!(false));
            inner.insert("has_originality_score".into(), json!(own.iter().any(|o| o.originality_score.is_some())));
            inner.insert("proxy_submitter".into(), Value::Null);
            inner.insert("proxy_submitter_id".into(), json!(vsub.proxy_submitter_id));
            json!({ "submission": Value::Object(inner) })
        })
        .collect()
}

/// `Submission#originality_data` for a submission without originality reports or vericite:
/// `turnitin_data.except(:webhook_info, :provider, :last_processed_attempt)` with
/// `view_report_url` added to each hash entry that lacks one.
fn current_originality_data(
    sub: &db::SgSubmission,
    a: &db::SgAssignment,
    anon_students_asg: bool,
    reports: &[db::SgOriginalityRow],
) -> (Map<String, Value>, HashSet<String>) {
    use canvas_db::serializer_assignment_rows::SimpleVal;
    fn to_json(v: SimpleVal) -> Value {
        match v {
            SimpleVal::Null => Value::Null,
            SimpleVal::Bool(b) => Value::Bool(b),
            SimpleVal::Int(n) => n.into(),
            SimpleVal::Float(f) => json_f64(f),
            SimpleVal::Str(s) => Value::String(s),
            SimpleVal::Array(xs) => Value::Array(xs.into_iter().map(to_json).collect()),
            SimpleVal::Map(kv) => Value::Object(kv.into_iter().map(|(k, v)| (k, to_json(v))).collect()),
        }
    }
    let td = canvas_db::submissions_rows::parse_legacy_turnitin_data(sub.turnitin_data.as_deref())
        .unwrap_or_default();
    let (prefix, ident) = if anon_students_asg {
        ("anonymous_submissions", sub.anonymous_id.clone().unwrap_or_default())
    } else {
        ("submissions", sub.user_id.to_string())
    };
    let attempt = sub.attempt.map(|n| n.to_string()).unwrap_or_default();
    // `legacy_turnitin_data.merge(data)`, then `view_report_url` on legacy hashes data didn't replace
    let data = report_data(sub, a, anon_students_asg, reports);
    let data_keys: HashSet<String> = data.keys().cloned().collect();
    let mut out = Map::new();
    for (key, val, needs_url) in td.entries {
        let mut v = to_json(val);
        if let (true, false, Value::Object(m)) = (needs_url, data_keys.contains(&key), &mut v) {
            m.insert(
                "view_report_url".into(),
                Value::String(format!(
                    "/courses/{}/assignments/{}/{prefix}/{ident}/turnitin/{key}?attempt={attempt}",
                    a.context_id, a.id
                )),
            );
        }
        out.insert(key, v);
    }
    out.extend(data);
    (out, data_keys)
}

/// `OriginalityReport::ORDERED_VALID_WORKFLOW_STATES.index(workflow_state) || -1`
fn report_state_index(o: &db::SgOriginalityRow) -> i32 {
    match o.workflow_state.as_str() {
        "pending" => 0,
        "error" => 1,
        "scored" => 2,
        _ => -1,
    }
}

/// `Submission#originality_reports_for_display` for a submission or version model:
/// `versioned_originality_reports` sorted by state then `updated_at`.
fn reports_for_display<'r>(
    s: &db::SgSubmission,
    reports: &'r [db::SgOriginalityRow],
) -> Vec<&'r db::SgOriginalityRow> {
    // `submitted_at` falls back to `updated_at` when there is a submission_type
    let Some(sat) = s.submission_type.as_ref().and(s.submitted_at.or(s.updated_at)) else {
        return vec![];
    };
    let micros = |t: NaiveDateTime| t.and_utc().timestamp_micros();
    let ids: Vec<String> = s
        .attachment_ids
        .as_deref()
        .map(|x| x.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let blank: Vec<String> = vec![String::new()];
    let id_or_blank = if ids.iter().all(|i| i.is_empty()) { &blank } else { &ids };
    let mut out: Vec<&db::SgOriginalityRow> = reports
        .iter()
        .filter(|o| o.submission_id == s.id)
        .filter(|o| {
            let aid = o.attachment_id.map(|a| a.to_string());
            o.submission_time.map(micros) == Some(micros(sat))
                || aid.as_ref().is_some_and(|a| ids.contains(a))
                || (o.submission_time.is_none()
                    && o.created_at > sat
                    && id_or_blank.contains(&aid.unwrap_or_default()))
        })
        .collect();
    out.sort_by_key(|o| (report_state_index(o), o.updated_at));
    out
}

/// The `data` half of `Submission#originality_data`: each displayed report by `asset_key`.
fn report_data(
    s: &db::SgSubmission,
    a: &db::SgAssignment,
    anon_students_asg: bool,
    reports: &[db::SgOriginalityRow],
) -> Map<String, Value> {
    let (prefix, ident) = if anon_students_asg {
        ("anonymous_submissions", s.anonymous_id.clone().unwrap_or_default())
    } else {
        ("submissions", s.user_id.to_string())
    };
    let attempt = s.attempt.map(|n| n.to_string()).unwrap_or_default();
    let mut out = Map::new();
    for o in reports_for_display(s, reports) {
        let key = match (o.attachment_id, o.submission_time) {
            (Some(aid), _) => format!("attachment_{aid}"),
            (None, Some(t)) => format!("submission_{}_{}", o.submission_id, t.format("%Y-%m-%dT%H:%M:%SZ")),
            (None, None) => format!("submission_{}", o.submission_id),
        };
        let score = o.originality_score.map(|v| (v * 100.0).round() / 100.0);
        let state = if o.workflow_state != "scored" {
            o.workflow_state.clone()
        } else {
            // `Turnitin.state_from_similarity_score`
            match score.unwrap_or(0.0) {
                v if v == 0.0 => "none",
                v if v < 25.0 => "acceptable",
                v if v < 50.0 => "warning",
                v if v < 75.0 => "problem",
                _ => "failure",
            }
            .to_string()
        };
        out.insert(
            key.clone(),
            json!({
                "similarity_score": score.map_or(Value::Null, json_f64),
                "state": state,
                "attachment_id": o.attachment_id,
                "report_url": o.originality_report_url,
                "view_report_url": format!(
                    "/courses/{}/assignments/{}/{prefix}/{ident}/originality_report/{key}?attempt={attempt}",
                    a.context_id, a.id
                ),
                "status": o.workflow_state,
                "error_message": o.error_message,
                "created_at": opt_time(Some(o.created_at)),
                "updated_at": opt_time(Some(o.updated_at)),
            }),
        );
    }
    out
}

pub(crate) fn parse_version_time(v: &Value) -> Option<NaiveDateTime> {
    if let Some(s) = v.as_str() {
        return super::common::parse_ruby_time(s);
    }
    if let Some(m) = v.as_object() {
        if let Some(s) = m.get("utc").or_else(|| m.get("time")).and_then(Value::as_str) {
            return super::common::parse_ruby_time(s);
        }
    }
    None
}

pub(crate) fn submission_word_count_pub(sub: &db::SgSubmission, use_body_wc: bool) -> Option<i32> {
    submission_word_count(sub, use_body_wc)
}

fn submission_tardiness(
    sub: &db::SgSubmission,
    a: &db::SgAssignment,
    now: NaiveDateTime,
) -> (bool, i64, bool, Option<String>) {
    // `Submission::Tardiness`
    let lp = sub.late_policy_status.as_deref().filter(|s| !s.is_empty());
    // `Submission#submitted_at` falls back to `updated_at` when there is a submission_type
    let effective_submitted_at = if sub.submission_type.is_some() {
        sub.submitted_at.or(sub.updated_at)
    } else {
        None
    };
    let seconds_late = if lp == Some("late") {
        sub.seconds_late_override.unwrap_or(0)
    } else if let Some(due) = sub.cached_due_date {
        let mut t = effective_submitted_at.unwrap_or(now);
        if sub.submission_type.as_deref() == Some("online_quiz") || sub.cached_quiz_lti.unwrap_or(false) {
            t -= chrono::TimeDelta::seconds(60);
        }
        if t <= due { 0 } else { (t - due).num_seconds() }
    } else {
        0
    };
    let excused = sub.excused.unwrap_or(false);
    let custom = sub.custom_grade_status_id.is_some();
    let late = if excused || custom {
        false
    } else if let Some(lp) = lp {
        lp == "late"
    } else {
        effective_submitted_at.is_some() && seconds_late > 0
    };
    let missing = if excused || custom || (sub.grader_id.is_some() && lp.is_none()) {
        false
    } else if let Some(lp) = lp {
        lp == "missing"
    } else {
        effective_submitted_at.is_none()
            && seconds_late > 0
            && (sub.cached_quiz_lti.unwrap_or(false)
                || a.submission_types.as_deref().is_some_and(|st| {
                    // `expects_submission?`
                    !st.is_empty() && !matches!(st, "none" | "not_graded" | "on_paper" | "wiki_page" | "external_tool")
                }))
    };
    let status = sub.late_policy_status.clone();
    (late, seconds_late, missing, status)
}

/// Rails `Submission#word_count` fallback: the summed `word_count` of the
/// versioned attachments when the body doesn't count.
fn word_count_with_attachments(wc: Option<i32>, vatts: &[Value]) -> Option<i32> {
    if wc.is_some() || vatts.is_empty() {
        return wc;
    }
    Some(
        vatts
            .iter()
            .filter_map(|v| v["attachment"]["word_count"].as_i64())
            .sum::<i64>() as i32,
    )
}

fn submission_word_count(sub: &db::SgSubmission, use_body_wc: bool) -> Option<i32> {
    // Rails `get_word_count_from_body?`
    if sub.body.is_none()
        || matches!(sub.submission_type.as_deref(), Some("online_quiz") | Some("online_upload"))
    {
        return None;
    }
    if use_body_wc {
        if let Some(wc) = sub.body_word_count {
            return Some(wc);
        }
    }
    let body = sub.body.as_deref()?;
    let stripped = strip_html_tags(body);
    let count = stripped.split_whitespace().count() as i32;
    Some(count)
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn entered_score(sub: &db::SgSubmission) -> Option<f64> {
    match (sub.score, sub.points_deducted) {
        (Some(s), Some(d)) => Some(s + d),
        (Some(s), None) => Some(s),
        _ => None,
    }
}

fn entered_grade(sub: &db::SgSubmission) -> Option<String> {
    sub.grade.clone()
}

fn sg_provisional_grade_patch(
    pg_opt: Option<&db::ProvisionalGradeRow>,
    sub: &db::SgSubmission,
    viewer_id: i64,
    anonymize_graders: bool,
    grader_anon_map: &HashMap<i64, String>,
    users_by_id: &HashMap<i64, db::SgUserRow>,
) -> Map<String, Value> {
    if let Some(pg) = pg_opt {
        let mut obj = provisional_grade_attributes(pg, sub);
        if anonymize_graders {
            obj.shift_remove("scorer_id");
            let anon = grader_anon_map.get(&pg.scorer_id).cloned();
            obj.insert("anonymous_grader_id".into(), json!(anon));
        } else {
            let name = users_by_id
                .get(&pg.scorer_id)
                .and_then(|u| u.name.as_deref());
            obj.insert("scorer_name".into(), json!(name));
        }
        obj
    } else {
        // Matches `ModeratedGrading::NullProvisionalGrade#grade_attributes` + `provisional_grade_to_json`
        let mut obj = Map::new();
        obj.insert("provisional_grade_id".into(), Value::Null);
        obj.insert("grade".into(), Value::Null);
        obj.insert("score".into(), Value::Null);
        obj.insert("graded_at".into(), Value::Null);
        obj.insert("scorer_id".into(), json!(viewer_id));
        obj.insert("graded_anonymously".into(), Value::Null);
        obj.insert("final".into(), json!(false));
        obj.insert("grade_matches_current_submission".into(), json!(true));
        if anonymize_graders {
            // NullProvisionalGrade uses string keys so `json.delete(:scorer_id)` leaves "scorer_id"
            // (which is viewer_id itself, never another grader!) and sets anonymous_grader_id = nil.
            obj.insert("anonymous_grader_id".into(), Value::Null);
        } else {
            let name = users_by_id.get(&viewer_id).and_then(|u| u.name.as_deref());
            obj.insert("scorer_name".into(), json!(name));
        }
        obj
    }
}

#[allow(clippy::too_many_arguments)]
fn sg_rubric_assessments_json(
    ras: &[&db::SgRubricAssessment],
    viewer_id: i64,
    anonymize_graders: bool,
    anon_students: bool,
    grader_comments_hidden: bool,
    student_ids_to_anon: &HashMap<i64, Option<String>>,
    grader_anon_map: &HashMap<i64, String>,
    users_by_id: &HashMap<i64, db::SgUserRow>,
) -> Vec<Value> {
    ras.iter()
        .map(|ra| {
            let mut obj = rubric_assessment_as_json(ra, users_by_id);
            // Insert `root_account_id` and `rubric_assessment_imports_id` before `assessor_name`
            // to match `assessment.as_json(methods: [:assessor_name], include_root: false)`
            let assessor_name = obj.shift_remove("assessor_name").unwrap_or(Value::Null);
            obj.insert("root_account_id".into(), json!(ra.root_account_id));
            obj.insert("rubric_assessment_imports_id".into(), Value::Null);
            obj.insert("assessor_name".into(), assessor_name);

            if anonymize_graders {
                obj.shift_remove("assessor_id");
                obj.insert(
                    "anonymous_assessor_id".into(),
                    json!(grader_anon_map.get(&ra.assessor_id).cloned()),
                );
                if ra.assessor_id != viewer_id {
                    obj.shift_remove("assessor_name");
                }
            }
            if anon_students {
                let uid = obj.shift_remove("user_id").and_then(|v| v.as_i64());
                let anon = uid.and_then(|u| student_ids_to_anon.get(&u).cloned().flatten());
                obj.insert("anonymous_user_id".into(), json!(anon));
            }
            let is_other_grader =
                !student_ids_to_anon.contains_key(&ra.assessor_id) && ra.assessor_id != viewer_id;
            if grader_comments_hidden && is_other_grader {
                if let Some(Value::Array(items)) = obj.get_mut("data") {
                    for datum in items {
                        if let Some(m) = datum.as_object_mut() {
                            m.shift_remove("comments");
                            m.shift_remove("comments_html");
                        }
                    }
                }
            }
            Value::Object(obj)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn sg_comments_json(
    p: &canvas_policy::Policy,
    a: &db::SgAssignment,
    comments: &[&db::SgCommentRow],
    viewer_id: i64,
    avatars_service: bool,
    anon_students_asg: bool,
    enc_key: &str,
    student_ids_to_anon: &HashMap<i64, Option<String>>,
    grader_anon_map: &HashMap<i64, String>,
) -> Vec<Value> {
    let display_avatars = avatars_service && !grade_as_group(a);
    let anon_students = !super::common::can_view_student_names(p, a, viewer_id, anon_students_asg);
    let anon_graders = !can_view_other_grader_identities(p, a, viewer_id);

    // Match `ANONYMOUS_MODERATED_JSON_ATTRIBUTES` exact key order:
    // attempt, author_id, author_name, cached_attachments, comment, created_at, draft,
    // group_comment_id, id, media_comment_id, media_comment_type, [avatar_path], publishable
    comments
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("attempt".into(), json!(c.attempt));
            obj.insert("author_id".into(), json!(c.author_id));
            obj.insert("author_name".into(), json!(c.author_name));
            let cached_atts = c
                .cached_attachments
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| yaml::decode(s).ok())
                .map(|y| yaml_to_json(&y))
                .unwrap_or_else(|| Value::Array(vec![]));
            obj.insert("cached_attachments".into(), cached_atts);
            obj.insert("comment".into(), json!(c.comment));
            obj.insert("created_at".into(), opt_time(c.created_at));
            obj.insert("draft".into(), json!(c.draft));
            obj.insert("group_comment_id".into(), json!(c.group_comment_id));
            obj.insert("id".into(), json!(c.id));
            obj.insert("media_comment_id".into(), json!(c.media_comment_id));
            obj.insert("media_comment_type".into(), json!(c.media_comment_type));
            if display_avatars {
                let av = c
                    .author_id
                    .map(|uid| avatar_path(enc_key, uid))
                    .unwrap_or_else(|| DEFAULT_AVATAR_FALLBACK.to_string());
                obj.insert("avatar_path".into(), json!(av));
            }
            obj.insert("publishable".into(), json!(c.draft && c.author_id == Some(viewer_id)));

            if let Some(aid) = c.author_id {
                if anon_students && student_ids_to_anon.contains_key(&aid) && aid != viewer_id {
                    obj.shift_remove("author_id");
                    obj.shift_remove("author_name");
                    obj.insert(
                        "anonymous_id".into(),
                        json!(student_ids_to_anon.get(&aid).cloned().flatten()),
                    );
                    if display_avatars {
                        obj.insert("avatar_path".into(), json!(DEFAULT_AVATAR_FALLBACK));
                    }
                } else if anon_graders && grader_anon_map.contains_key(&aid) {
                    obj.shift_remove("author_id");
                    obj.insert("anonymous_id".into(), json!(grader_anon_map[&aid]));
                    if aid != viewer_id {
                        if display_avatars {
                            obj.insert("avatar_path".into(), json!(DEFAULT_AVATAR_FALLBACK));
                        }
                        obj.shift_remove("author_name");
                    }
                }
            }
            Value::Object(obj)
        })
        .collect()
}
