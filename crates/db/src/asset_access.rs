//! Shared rules of `AssetUserAccess#log`, and the request's accessed asset.

tokio::task_local! {
    /// `@accessed_asset`/`@access` for the request being served: the last
    /// asset user access a handler logged, which `log_participation` links
    /// to the request's page view.
    static ACCESSED: std::cell::Cell<Option<Accessed>>;
    /// Asset user access writes waiting for the request's answer.
    static DEFERRED: std::cell::RefCell<Vec<Write>>;
}

type Write = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), sqlx::Error>> + Send>>;

/// The row `AssetUserAccess.log` wrote and whether its level was
/// `participate` or `submit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accessed {
    pub id: i64,
    pub participated: bool,
}

/// Runs `f` with an empty accessed-asset slot; returns its output, the
/// last access a writer recorded inside it, and the first error of the
/// [`after_answer`] writes. Those run after `f`, and only when `answered`
/// says Rust answered its output itself.
pub async fn scope<F: std::future::Future>(
    f: F,
    answered: impl FnOnce(&F::Output) -> bool,
) -> (F::Output, Option<Accessed>, Option<sqlx::Error>) {
    ACCESSED
        .scope(std::cell::Cell::new(None), DEFERRED.scope(std::cell::RefCell::new(vec![]), async {
            let out = f.await;
            let writes = DEFERRED.with(|d| std::mem::take(&mut *d.borrow_mut()));
            let mut error = None;
            if answered(&out) {
                for w in writes {
                    if let Err(e) = w.await {
                        error.get_or_insert(e);
                    }
                }
            }
            (out, ACCESSED.with(|c| c.get()), error)
        }))
        .await
}

/// `AssetUserAccess.log` runs in Rails' `log_page_view` after_action: once
/// the action answered. Inside a [`scope`] the write waits for the answer and
/// is dropped when the request goes to Rails, which logs its own; outside
/// one it runs now.
pub async fn after_answer(
    write: impl std::future::Future<Output = Result<(), sqlx::Error>> + Send + 'static,
) -> Result<(), sqlx::Error> {
    let mut write = Some(Box::pin(write) as Write);
    let _ = DEFERRED.try_with(|d| d.borrow_mut().push(write.take().expect("write")));
    match write {
        Some(w) => w.await,
        None => Ok(()),
    }
}

/// Notes the row a writer logged, for the request's page view.
pub fn record(id: i64, participated: bool) {
    let _ = ACCESSED.try_with(|c| c.set(Some(Accessed { id, participated })));
}

/// Localize the trailing Switchman global ID in an `asset_code` (e.g.
/// `"quizzes:course_20000000000001"` -> `"quizzes:course_1"`), matching
/// `ApplicationController#log_asset_access`'s `asset.shard.activate`.
pub fn local_asset_code(code: &str) -> String {
    let Some((head, tail)) = code.rsplit_once('_') else {
        return code.to_owned();
    };
    let Ok(id) = tail.parse::<i64>() else {
        return code.to_owned();
    };
    let gid = canvas_core::id::GlobalId(id);
    if gid.shard() == 0 {
        code.to_owned()
    } else {
        format!("{head}_{}", gid.local())
    }
}

/// Match `AssetUserAccess#infer_defaults`: `AssetUserAccess.log` runs on
/// `Shard.current` (the default shard), where looking up an asset on another
/// shard returns `nil` so `display_name` is `NULL`.
pub fn default_shard_display_name<'a>(context_id: i64, name: Option<&'a str>) -> Option<&'a str> {
    if canvas_core::id::GlobalId(context_id).shard() == 0 {
        name
    } else {
        None
    }
}

/// `AssetUserAccess#log` for `log_asset_access(asset, category, group, "submit")`:
/// participate_score bumps, view_score doesn't, action_level becomes participate.
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_submit(
    pool: &sqlx::PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    title: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    log_level(pool, user_id, course_id, root_account_id, asset_code, asset_category, asset_group_code, title, false, now).await
}

/// `log_action`: "participate" bumps view_score too, "submit" doesn't.
#[allow(clippy::too_many_arguments)]
async fn log_level(
    pool: &sqlx::PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    title: Option<&str>,
    view: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let asset_code = local_asset_code(asset_code);
    let asset_category = asset_category.to_owned();
    let asset_group_code = local_asset_code(asset_group_code);
    let title = default_shard_display_name(course_id, title).map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let title = title.as_deref();
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM asset_user_accesses
             WHERE user_id = $1 AND asset_code = $2 AND context_type = 'Course' AND context_id = $3
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(asset_code)
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
        // `membership_type ||= @context_membership.class`
        let membership_type = crate::courses_rows::first_course_enrollment_type(pool, course_id, user_id).await?;
        let id: i64 = match existing {
            Some(id) => {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                    "UPDATE asset_user_accesses
                     SET participate_score = COALESCE(participate_score, 0) + 1, action_level = 'participate',
                         view_score = CASE WHEN $6 THEN COALESCE(view_score, 0) + 1 ELSE view_score END,
                         last_access = $2, updated_at = $2,
                         asset_category = COALESCE(asset_category, $3), asset_group_code = COALESCE(asset_group_code, $4),
                         membership_type = COALESCE(membership_type, $5)
                     WHERE id = $1",
                )
                .bind(id)
                .bind(now)
                .bind(asset_category)
                .bind(asset_group_code)
                .bind(membership_type.as_deref())
                .bind(view)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
                id
            }
            None => {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __raw = sqlx::query_scalar(
                    "INSERT INTO asset_user_accesses
                       (asset_code, asset_group_code, user_id, context_id, context_type, last_access,
                        created_at, updated_at, asset_category, participate_score, action_level,
                        display_name, membership_type, root_account_id, view_score)
                     VALUES ($1, $2, $3, $4, 'Course', $5, $5, $5, $6, 1, 'participate', $7, $8, $9, $10)
                     RETURNING id",
                )
                .bind(asset_code)
                .bind(asset_group_code)
                .bind(scope.stored(user_id)?)
                .bind(scope.stored(course_id)?)
                .bind(now)
                .bind(asset_category)
                .bind(display_name(asset_code, title))
                .bind(membership_type.as_deref())
                .bind(scope.stored(root_account_id)?)
                .bind(view.then_some(1.0_f64))
                .fetch_one(&mut *scope.tx)
                .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
            }
        };
        record(id, true);
        Ok(())
    })
    .await
}

/// `log_asset_access(@assignment, "assignments", nil, "submit")`.
pub async fn log_submit_assignment(
    pool: &sqlx::PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    assignment_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_one(pool)
        .await?;
    let code = format!("assignment_{assignment_id}");
    log_submit(pool, user_id, course_id, root_account_id, &code, "assignments", "unknown", title.as_deref(), now).await
}

/// `log_asset_access(assignment, "assignments", nil, "participate")`, as
/// GraphQLController#prep_page_view_for_submit logs it.
pub async fn log_participate_assignment(
    pool: &sqlx::PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    assignment_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_one(pool)
        .await?;
    let code = format!("assignment_{assignment_id}");
    log_level(pool, user_id, course_id, root_account_id, &code, "assignments", "unknown", title.as_deref(), true, now).await
}

/// `Context::ASSET_TYPES`, as asset string prefixes.
const ASSET_TYPES: &[&str] = &[
    "announcement", "assessment_question", "assessment_question_bank", "assignment", "assignment_group",
    "attachment", "calendar_event", "collaboration", "content_tag", "context_external_tool", "context_module",
    "discussion_entry", "discussion_topic", "folder", "learning_outcome", "learning_outcome_group",
    "media_object", "progress", "quiz", "quiz_group", "quiz_question", "quiz_submission", "rubric",
    "rubric_association", "submission", "web_conference", "wiki", "wiki_page", "eportfolio",
];

/// `asset_display_name`: the asset found from the code's last part names the
/// row. A context code (`syllabus:course_1`) finds no asset, so it is nil.
pub fn display_name<'a>(asset_code: &str, given: Option<&'a str>) -> Option<&'a str> {
    let asset = asset_code.rsplit(':').next().unwrap_or(asset_code);
    let kind = asset.rsplit_once('_').map_or(asset, |(k, _)| k);
    (kind == "enrollment" || ASSET_TYPES.contains(&kind)).then_some(given).flatten()
}

#[cfg(test)]
mod tests {
    use super::display_name;

    #[test]
    fn context_codes_have_no_name() {
        assert_eq!(display_name("syllabus:course_1", Some("Course")), None);
        assert_eq!(display_name("topics:group_2", Some("topics")), None);
        assert_eq!(display_name("quizzes:quiz_3", Some("Q")), Some("Q"));
        assert_eq!(display_name("discussion_topic_4", Some("T")), Some("T"));
        assert_eq!(display_name("enrollment_5", Some("Kid")), Some("Kid"));
    }
}
