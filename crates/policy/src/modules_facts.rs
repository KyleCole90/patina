//! Rows and loader for `ContextModule` and `ContentTag` policy rules.

use std::collections::{BTreeSet, HashMap};

use sqlx::{FromRow, PgPool};

use crate::facts::Facts;
use crate::ids::{AccountId, CourseId, UserId};
use crate::load::{Scope, load};

/// Scope for loading `ModulesFacts` alongside base `Facts`.
#[derive(Clone, Debug, Default)]
pub struct ModulesScope {
    pub users: Vec<UserId>,
    pub accounts: Vec<AccountId>,
    pub courses: Vec<CourseId>,
    pub context_modules: Vec<i64>,
    pub content_tags: Vec<i64>,
}

/// Extra rows needed by `ContextModule` and `ContentTag` policy rules.
#[derive(Clone, Debug, Default)]
pub struct ModulesFacts {
    pub context_modules: HashMap<i64, ContextModule>,
    pub content_tags: HashMap<i64, ContentTag>,
}

#[derive(Clone, Debug)]
pub struct ContextModule {
    pub id: i64,
    pub course: CourseId,
    pub workflow_state: String,
}

impl ContextModule {
    pub fn active(&self) -> bool {
        self.workflow_state == "active"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentTagContext {
    Course(CourseId),
    Account(AccountId),
    Other,
}

#[derive(Clone, Debug)]
pub struct ContentTag {
    pub id: i64,
    pub context: ContentTagContext,
}

#[derive(FromRow)]
struct ContextModuleRow {
    id: i64,
    context_id: i64,
    context_type: String,
    workflow_state: String,
}

#[derive(FromRow)]
struct ContentTagRow {
    id: i64,
    context_id: i64,
    context_type: String,
}

fn uniq_i64(it: impl IntoIterator<Item = i64>) -> Vec<i64> {
    it.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// Populates `facts.modules` for the given module and content_tag ids.
/// Assumes all referenced courses and accounts are already loaded in `facts`.
pub async fn load_into(
    pool: &PgPool,
    facts: &mut Facts,
    context_modules: &[i64],
    content_tags: &[i64],
) -> Result<(), sqlx::Error> {
    let cm_ids = uniq_i64(context_modules.iter().copied());
    if !cm_ids.is_empty() {
        let rows: Vec<ContextModuleRow> = sqlx::query_as(
            "SELECT id, context_id, context_type, workflow_state
             FROM public.context_modules WHERE id = ANY($1)",
        )
        .bind(&cm_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            if r.context_type == "Course" {
                facts.modules.context_modules.insert(
                    r.id,
                    ContextModule {
                        id: r.id,
                        course: CourseId(r.context_id),
                        workflow_state: r.workflow_state,
                    },
                );
            }
        }
    }

    let ct_ids = uniq_i64(content_tags.iter().copied());
    if !ct_ids.is_empty() {
        let rows: Vec<ContentTagRow> = sqlx::query_as(
            "SELECT id, context_id, context_type
             FROM public.content_tags WHERE id = ANY($1)",
        )
        .bind(&ct_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            let context = match r.context_type.as_str() {
                "Course" => ContentTagContext::Course(CourseId(r.context_id)),
                "Account" => ContentTagContext::Account(AccountId(r.context_id)),
                _ => ContentTagContext::Other,
            };
            facts.modules.content_tags.insert(r.id, ContentTag { id: r.id, context });
        }
    }

    Ok(())
}

/// Loads base `Facts` plus `facts.modules` for `scope`.
pub async fn load_modules(pool: &PgPool, scope: &ModulesScope) -> Result<Facts, sqlx::Error> {
    let cm_ids = uniq_i64(scope.context_modules.iter().copied());
    let cm_rows: Vec<ContextModuleRow> = if cm_ids.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, context_id, context_type, workflow_state
             FROM public.context_modules WHERE id = ANY($1)",
        )
        .bind(&cm_ids)
        .fetch_all(pool)
        .await?
    };

    let ct_ids = uniq_i64(scope.content_tags.iter().copied());
    let ct_rows: Vec<ContentTagRow> = if ct_ids.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, context_id, context_type
             FROM public.content_tags WHERE id = ANY($1)",
        )
        .bind(&ct_ids)
        .fetch_all(pool)
        .await?
    };

    let all_courses: Vec<CourseId> = uniq_i64(
        scope
            .courses
            .iter()
            .map(|c| c.0)
            .chain(
                cm_rows
                    .iter()
                    .filter(|r| r.context_type == "Course")
                    .map(|r| r.context_id),
            )
            .chain(
                ct_rows
                    .iter()
                    .filter(|r| r.context_type == "Course")
                    .map(|r| r.context_id),
            ),
    )
    .into_iter()
    .map(CourseId)
    .collect();

    let all_accounts: Vec<AccountId> = uniq_i64(
        scope.accounts.iter().map(|a| a.0).chain(
            ct_rows
                .iter()
                .filter(|r| r.context_type == "Account")
                .map(|r| r.context_id),
        ),
    )
    .into_iter()
    .map(AccountId)
    .collect();

    let base_scope = Scope {
        users: scope.users.clone(),
        accounts: all_accounts,
        courses: all_courses,
    };
    let mut facts = load(pool, &base_scope).await?;

    for r in cm_rows {
        if r.context_type == "Course" {
            facts.modules.context_modules.insert(
                r.id,
                ContextModule {
                    id: r.id,
                    course: CourseId(r.context_id),
                    workflow_state: r.workflow_state,
                },
            );
        }
    }

    for r in ct_rows {
        let context = match r.context_type.as_str() {
            "Course" => ContentTagContext::Course(CourseId(r.context_id)),
            "Account" => ContentTagContext::Account(AccountId(r.context_id)),
            _ => ContentTagContext::Other,
        };
        facts.modules.content_tags.insert(r.id, ContentTag { id: r.id, context });
    }

    Ok(facts)
}
