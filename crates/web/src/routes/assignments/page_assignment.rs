//! `LearningObjectDatesController#update` for a Mastery Paths page given a
//! `noop_id` override (`wiki_page_needs_assignment?`): `apply_assignment_parameters`
//! builds the page's Assignment, then the date update runs against it.

use canvas_db::assignments_submittable as sdb;
use canvas_db::pages_store;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId};

use super::CwPerm;
use crate::api::{Call, Fallback, Param};

/// What the page's create needs, checked before anything is written.
pub(super) struct Prep {
    title: String,
    wiki_id: i64,
    page_id: i64,
    has_students: bool,
    deprioritize: bool,
}

/// `wiki_page_needs_assignment?` plus every check the date update would make on
/// the new assignment, so nothing falls back once the assignment exists.
pub(super) async fn prepare(call: &Call, course: &canvas_db::serializer_rows::Course, wiki_id: i64, page_id: i64) -> Result<Prep, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let fb = |why| Err(Fallback(why));
    let Some(page) = pages_store::find_page_by_id(pool, wiki_id, page_id, false).await? else {
        return fb("learning_object_dates page mastery paths page row");
    };
    // `restore_old_assignment`, and an unpublished page's assignment
    if page.old_assignment_id.is_some() || page.workflow_state != "active" {
        return fb("learning_object_dates page mastery paths old or unpublished page");
    }
    let gscope = GroupScope { courses: vec![CourseId(course.id)], ..GroupScope::default() };
    let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
    let (acc, locked, no_group, deprioritize) = perm
        .ask(|p| {
            let (acc, locked) = p.inherited_setting(AccountId(course.account_id), "conditional_release", false);
            (
                acc,
                locked,
                p.feature_enabled(p.site_admin(), "wiki_page_mastery_path_no_assignment_group"),
                p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"),
            )
        })
        .await?;
    let cs = Settings::parse(course.settings.as_deref());
    let conditional_release = if locked || cs.get("conditional_release").is_none() { acc } else { cs.truthy("conditional_release") };
    // without conditional release Rails updates the page itself; without the flag
    // the assignment joins a group (`ensure_assignment_group`)
    if !conditional_release || !no_group {
        return fb("learning_object_dates page mastery paths settings");
    }
    // the date update's own checks: only noop overrides and no dates
    let null = |v: Option<&Param>| v.is_none_or(|v| matches!(v, Param::Null) || v.text() == Some(""));
    for k in ["due_at", "unlock_at", "lock_at", "reply_to_topic_due_at", "required_replies_due_at", "peer_review"] {
        if !null(call.params.value(k)) {
            return fb("learning_object_dates page mastery paths dates");
        }
    }
    let Some(Param::List(list)) = call.params.value("assignment_overrides") else {
        return fb("learning_object_dates page mastery paths overrides");
    };
    for item in list {
        let Param::Hash(h) = item else {
            return fb("learning_object_dates page mastery paths overrides");
        };
        let noop_ok = h.get("noop_id").and_then(Param::text).is_some_and(|s| s.trim().parse::<i64>().is_ok());
        let others = h.iter().any(|(k, v)| match k.as_str() {
            "noop_id" | "title" | "unassign_item" => false,
            k if k.ends_with("_at") || k.starts_with("peer_review_") => !null(Some(v)),
            _ => true,
        });
        if !noop_ok || others || h.get("unassign_item").is_some_and(super::param_to_bool) {
            return fb("learning_object_dates page mastery paths overrides");
        }
    }
    let cmeta = canvas_db::assignments_store::course_write_meta(pool, course.id).await?;
    if canvas_db::assignments_store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?
        || canvas_db::assignments_store::course_has_graded_submissions(pool, course.id).await?
        || canvas_db::assignments_store::any_notifications_exist(pool).await?
        || call.ctx.login.is_none()
    {
        return fb("learning_object_dates page mastery paths course state");
    }
    let has_students = canvas_db::assignments_store::course_has_student_enrollments(pool, course.id).await?;
    Ok(Prep { title: page.title.clone().unwrap_or_default(), wiki_id, page_id, has_students, deprioritize })
}

/// The page's sync save: the Assignment (`not_graded`, `wiki_page`, no group),
/// the page linked and versioned, then the new assignment's callbacks.
pub(super) async fn create(call: &Call, course: &canvas_db::serializer_rows::Course, prep: &Prep) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let lti_context_id = super::random_uuid_v4()?;
    let asg_id = sdb::insert_wiki_page_assignment(pool, course.id, course.root_account_id, &prep.title, &lti_context_id, now).await?;
    sdb::link_page_assignment(pool, prep.page_id, asg_id, now).await?;
    let mut conn = pool.acquire().await?;
    if let Some(page) = pages_store::find_page_by_id(pool, prep.wiki_id, prep.page_id, false).await? {
        let yaml = crate::routes::pages::json::encode_version_yaml(&page);
        pages_store::insert_version(&mut conn, page.id, &yaml, now).await?;
    }
    pages_store::touch_wiki_and_context(&mut conn, prep.wiki_id, "Course", course.id, now).await?;
    drop(conn);
    super::api_crud::write_create_versions(pool, super::api_crud::CreateCaller::Rest, asg_id, now).await?;
    canvas_db::assignments_store::create_default_post_policy(pool, course.id, asg_id, course.root_account_id, now).await?;
    canvas_db::assignments_store::mark_course_progressions_outdated(pool, course.id).await?;
    // `update_cached_due_dates` on a new record: inline in test mode
    // (`delay_if_production`), queued otherwise
    if prep.has_students && call.ctx.app.test_mode {
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                update_grades: true,
                deprioritize_nonactive: prep.deprioritize,
                checkpoints: false,
                executing_user: None,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if prep.has_students {
        super::enqueue_slm_recompute(pool, course.id, vec![asg_id], true, None, "rust:learning_object_dates#page_assignment", now).await?;
    }
    Ok(asg_id)
}
