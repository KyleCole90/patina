//! The part of `routes::assignments::page_assignment` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/page_assignment.rs.

use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId};

use super::CwPerm;
use crate::api::{Call, Fallback};

pub async fn settings(call: &Call, course: &canvas_db::serializer_rows::Course) -> Result<(bool, bool, bool), Fallback> {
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
    Ok((conditional_release, no_group, deprioritize))
}
