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
use crate::api::{Call, Fallback};

/// What the page's create needs, checked before anything is written.
pub(super) struct Prep {
    title: String,
    wiki_id: i64,
    page_id: i64,
    old_id: Option<i64>,
    published: bool,
    no_group: bool,
    has_students: bool,
    deprioritize: bool,
}

/// `wiki_page_needs_assignment?` plus every check the date update would make on
/// the new assignment, so nothing falls back once the assignment exists.
pub(super) async fn prepare(call: &Call, course: &canvas_db::serializer_rows::Course, wiki_id: i64, page_id: i64) -> Result<Option<Prep>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let page = pages_store::find_page_by_id(pool, wiki_id, page_id, false).await?.ok_or(Fallback::NOT_FOUND)?;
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
    if !conditional_release {
        return Ok(None);
    }
    let has_students = canvas_db::assignments_store::course_has_student_enrollments(pool, course.id).await?;
    Ok(Some(Prep {
        title: page.title.unwrap_or_default(),
        old_id: page.old_assignment_id,
        published: page.workflow_state == "active",
        wiki_id, page_id, no_group, has_students, deprioritize,
    }))
}

/// Reuse the deleted assignment before syncing and versioning the page.
/// The first save of a restored assignment still has its original title.
pub(super) async fn create(call: &Call, course: &canvas_db::serializer_rows::Course, prep: &Prep) -> Result<i64, Fallback> {
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let state = if prep.published { "published" } else { "unpublished" };
    let restored = match prep.old_id {
        Some(id) if sdb::restore_page_assignment(pool, id, course.id, now).await? => Some(id),
        _ => None,
    };
    let leading = &["workflow_state", "context_type", "title", "points_possible"];
    let asg_id = if let Some(id) = restored {
        let saved = av::load_attrs(pool, id).await.map_err(Fallback::after_write)?;
        av::insert_version_now(pool, id, &saved.version_yaml(leading), now).await?;
        id
    } else {
        let lti_context_id = super::random_uuid_v4()?;
        let group = if prep.no_group {
            None
        } else {
            Some(canvas_db::assignments_store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now).await?.id)
        };
        sdb::insert_wiki_page_assignment(pool, course.id, course.root_account_id, &prep.title, &lti_context_id, state, group, now).await?
    };
    sdb::link_page_assignment(pool, prep.page_id, asg_id, now).await?;
    let mut conn = pool.acquire().await?;
    if let Some(page) = pages_store::find_page_by_id(pool, prep.wiki_id, prep.page_id, false).await? {
        let lead = ["wiki_id", "assignment_id", "context_id", "context_type", "url", "publish_at", "title", "old_assignment_id", "body"];
        let yaml = crate::routes::pages::json::page_version_yaml(&mut conn, &page, false, &lead, &zone)
            .await.map_err(Fallback::after_write)?;
        pages_store::insert_version(&mut conn, page.id, &yaml, now).await?;
    }
    pages_store::touch_wiki_and_context(&mut conn, prep.wiki_id, "Course", course.id, now).await?;
    drop(conn);
    if restored.is_some() || !prep.published {
        super::refresh_participation_counts(pool, course.id, 1, now).await.map_err(Fallback::after_write)?;
    }
    if restored.is_some() {
        if sdb::sync_page_assignment(pool, asg_id, &prep.title, state, now).await? {
            let saved = av::load_attrs(pool, asg_id).await.map_err(Fallback::after_write)?;
            av::insert_version_now(pool, asg_id, &saved.version_yaml(leading), now).await?;
        }
        return Ok(asg_id);
    }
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
