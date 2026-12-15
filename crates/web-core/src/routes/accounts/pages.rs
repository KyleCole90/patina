//! The part of `routes::accounts::pages` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/pages.rs.

use canvas_db::accounts_roles_rows as rdb;
use serde_json::{Value, json};
use crate::api::Fallback;
use crate::page::AccountShell;

/// `Role.course_role_data_for_account(account, current_user)` for `COURSE_ROLES`;
/// `ctx` must have the `add_*_to_course` and `remove_*_from_course` rights loaded.
pub async fn course_roles_json(
    pool: &canvas_db::PgPool,
    root_id: i64,
    account_id: i64,
    ctx: &AccountShell,
) -> Result<Vec<Value>, Fallback> {
    course_roles_json_in(pool, root_id, account_id, ctx, "en").await
}

pub async fn course_roles_json_in(
    pool: &canvas_db::PgPool,
    root_id: i64,
    account_id: i64,
    ctx: &AccountShell,
    locale: &str,
) -> Result<Vec<Value>, Fallback> {
    let built_in = rdb::built_in_roles(pool, root_id).await?;
    let chain = canvas_db::accounts_rows::account_chain(pool, account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let custom_roles = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;

    let role_defs: &[(&str, &str, &str, &str, &str, bool, bool)] = &[
        (
            "StudentEnrollment",
            "roles.student",
            "Student",
            "roles.students",
            "Students",
            ctx.can("add_student_to_course"),
            ctx.can("remove_student_from_course"),
        ),
        (
            "TeacherEnrollment",
            "roles.teacher",
            "Teacher",
            "roles.teachers",
            "Teachers",
            ctx.can("add_teacher_to_course"),
            ctx.can("remove_teacher_from_course"),
        ),
        (
            "TaEnrollment",
            "roles.ta",
            "TA",
            "roles.tas",
            "TAs",
            ctx.can("add_ta_to_course"),
            ctx.can("remove_ta_from_course"),
        ),
        (
            "DesignerEnrollment",
            "roles.designer",
            "Designer",
            "roles.designers",
            "Designers",
            ctx.can("add_designer_to_course"),
            ctx.can("remove_designer_from_course"),
        ),
        (
            "ObserverEnrollment",
            "roles.observer",
            "Observer",
            "roles.observers",
            "Observers",
            ctx.can("add_observer_to_course"),
            ctx.can("remove_observer_from_course"),
        ),
    ];

    let mut course_roles = Vec::new();
    for &(base_name, label_k, label_d, plural_k, plural_d, addable, deleteable) in role_defs {
        let Some(bi) = built_in.iter().find(|r| r.name == base_name) else {
            return Err(Fallback::nil_method("id"));
        };
        let label = crate::i18n::t(locale, label_k, label_d, &[]);
        let plural = crate::i18n::t(locale, plural_k, plural_d, &[]);
        course_roles.push(json!({
            "base_role_name": base_name,
            "name": base_name,
            "label": label,
            "plural_label": plural,
            "id": bi.id,
            "addable_by_user": addable,
            "deleteable_by_user": deleteable,
        }));
        for cr in custom_roles.iter().filter(|r| r.base_role_type == base_name) {
            course_roles.push(json!({
                "id": cr.id,
                "base_role_name": cr.base_role_type,
                "name": cr.name,
                "label": cr.name,
                "asset_string": format!("role_{}", cr.id),
                "workflow_state": cr.workflow_state,
                "addable_by_user": addable,
                "deleteable_by_user": deleteable,
            }));
        }
    }
    Ok(course_roles)
}
