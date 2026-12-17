//! What course and account navigation reads: the context rows, the LTI
//! tools that add tabs, whether a course has each kind of content, and the
//! course badge count the layout prints.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The `courses` columns a course page shell reads.
#[derive(Clone, Debug, FromRow)]
pub struct NavCourse {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    /// `serialize :tab_configuration`: a Psych YAML array of hashes.
    pub tab_configuration: Option<String>,
    pub time_zone: Option<String>,
    pub horizon_course: bool,
    pub homeroom_course: bool,
    pub template: bool,
    pub workflow_state: String,
    /// The term's name: `Default Term` hides the left side's subtitle.
    pub term_name: Option<String>,
    /// The course's settings YAML (`large_roster`).
    pub settings: Option<String>,
}

pub async fn course(pool: &PgPool, id: i64) -> Result<Option<NavCourse>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.name, c.course_code, c.account_id, c.root_account_id, c.tab_configuration,
                c.time_zone, c.horizon_course, c.homeroom_course, c.template, c.workflow_state,
                t.name AS term_name, c.settings
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The `accounts` columns an account page shell reads.
#[derive(Clone, Debug, FromRow)]
pub struct NavAccount {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub allow_sis_import: bool,
    pub default_time_zone: Option<String>,
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<NavAccount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, allow_sis_import,
                default_time_zone
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An active LTI tool (`ContextExternalTool.active`) with its placements.
#[derive(Clone, Debug, FromRow)]
pub struct NavTool {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub name: String,
    /// `serialize :settings`: Psych YAML (a HashWithIndifferentAccess).
    pub settings: Option<String>,
    pub lti_version: String,
    pub developer_key_id: Option<i64>,
    pub tool_id: Option<String>,
    pub domain: Option<String>,
    pub placements: Vec<String>,
}

/// Every active tool, anywhere. A page reads them by context.
pub async fn active_tools(pool: &PgPool) -> Result<Vec<NavTool>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.context_type, t.context_id, t.name, t.settings, t.lti_version,
                t.developer_key_id, t.tool_id, t.domain,
                COALESCE(array_agg(p.placement_type::text) FILTER (WHERE p.placement_type IS NOT NULL), '{}') AS placements
         FROM public.context_external_tools t
         LEFT JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
         WHERE t.workflow_state NOT IN ('deleted', 'disabled')
         GROUP BY t.id ORDER BY t.id",
    )
    .fetch_all(pool)
    .await
}

/// `Context#active_record_types` for the tabs a course can mark unused,
/// plus enabled collaboration/conference plugin flags for `Course#tabs_available`.
#[derive(Clone, Copy, Debug, Default, FromRow)]
pub struct CourseContent {
    pub files: bool,
    pub modules: bool,
    pub quizzes: bool,
    pub assignments: bool,
    pub pages: bool,
    /// The course's `allow_student_wiki_edits` column (set on save from
    /// `default_wiki_editing_roles`): the Pages tab's `additional_check`.
    pub student_wiki_edits: bool,
    pub announcements: bool,
    pub outcomes: bool,
    pub discussions: bool,
    pub has_collaborations: bool,
    pub wimba_plugin: bool,
    pub bbb_plugin: bool,
    /// Set by the page after checking conference_selection_lti_placement
    /// and the tool's deployment. The label uses plugins only.
    #[sqlx(default)]
    pub conference_lti: bool,
    #[sqlx(default)]
    pub smart_search: bool,
    #[sqlx(default)]
    pub youtube_migration: bool,
}

impl CourseContent {
    pub fn has_conference_plugin(&self) -> bool {
        self.bbb_plugin || self.wimba_plugin
    }

    /// `WebConference.conference_tab_name` (`Canvas::Plugin.all_for_tag` sorts by id: `big_blue_button` before `wimba`).
    pub fn conference_tab_name(&self) -> &'static str {
        match (self.bbb_plugin, self.wimba_plugin) {
            (true, true) => "BigBlueButton Wimba",
            (true, false) => "BigBlueButton",
            (false, true) => "Wimba",
            (false, false) => "Conferences",
        }
    }
}

pub async fn course_content(pool: &PgPool, course: i64) -> Result<CourseContent, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.attachments WHERE context_type = 'Course' AND context_id = $1 AND file_state = 'available') AS files,
           EXISTS (SELECT 1 FROM public.context_modules WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active') AS modules,
           (EXISTS (SELECT 1 FROM public.quizzes WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted')
            OR EXISTS (SELECT 1 FROM public.assignments a JOIN public.content_tags ct ON ct.context_type = 'Assignment' AND ct.context_id = a.id
                       JOIN public.context_external_tools t ON ct.content_type = 'ContextExternalTool' AND t.id = ct.content_id
                       WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
                         AND a.submission_types = 'external_tool' AND t.tool_id = 'Quizzes 2')) AS quizzes,
           EXISTS (SELECT 1 FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted') AS assignments,
           EXISTS (SELECT 1 FROM public.wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active') AS pages,
           COALESCE((SELECT allow_student_wiki_edits FROM public.courses WHERE id = $1), false) AS student_wiki_edits,
           EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type = 'Announcement' AND workflow_state <> 'deleted') AS announcements,
           EXISTS (SELECT 1 FROM public.content_tags ct JOIN public.learning_outcomes o ON o.id = ct.content_id WHERE ct.context_type = 'Course' AND ct.context_id = $1 AND ct.tag_type = 'learning_outcome_association' AND ct.workflow_state <> 'deleted' AND ct.content_type = 'LearningOutcome') AS outcomes,
           EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type IS NULL AND workflow_state <> 'deleted') AS discussions,
           (EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name IN ('etherpad', 'google_drive'))
            OR EXISTS (SELECT 1 FROM public.context_external_tools t
                       JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
                       WHERE p.placement_type = 'collaboration' AND t.workflow_state NOT IN ('deleted', 'disabled')
                         AND ((t.context_type = 'Course' AND t.context_id = $1)
                              OR (t.context_type = 'Account' AND t.context_id IN (
                                  WITH RECURSIVE chain AS (
                                    SELECT account_id AS id FROM public.courses WHERE id = $1
                                    UNION ALL
                                    SELECT a.parent_account_id FROM public.accounts a JOIN chain ch ON a.id = ch.id WHERE a.parent_account_id IS NOT NULL
                                  ) SELECT id FROM chain
                              ))))) AS has_collaborations,
           EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name = 'wimba') AS wimba_plugin,
           EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name = 'big_blue_button') AS bbb_plugin",
    )
    .bind(course)
    .fetch_one(pool)
    .await
}

/// `associated_courses.not_deleted.any?` for an account.
pub async fn account_has_courses(pool: &PgPool, account: i64, root: bool) -> Result<bool, sqlx::Error> {
    let sql = if root {
        "SELECT EXISTS (SELECT 1 FROM public.courses WHERE root_account_id = $1 AND workflow_state <> 'deleted')"
    } else {
        "SELECT EXISTS (SELECT 1 FROM public.courses c WHERE c.workflow_state <> 'deleted' AND EXISTS
           (SELECT 1 FROM public.course_account_associations a
            WHERE a.course_id = c.id AND a.account_id = $1 AND a.course_section_id IS NULL))"
    };
    sqlx::query_scalar(sql).bind(account).fetch_one(pool).await
}

/// A user's `Submission` `ContentParticipationCount` in a course.
#[derive(Clone, Copy, Debug, FromRow)]
pub struct BadgeCount {
    pub unread_count: i32,
    pub updated_at: NaiveDateTime,
}

pub async fn badge_count(pool: &PgPool, course: i64, user: i64) -> Result<Option<BadgeCount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT unread_count, updated_at FROM public.content_participation_counts
         WHERE context_type = 'Course' AND context_id = $1 AND user_id = $2 AND content_type = 'Submission'
         ORDER BY id LIMIT 1",
    )
    .bind(course)
    .bind(user)
    .fetch_optional(pool)
    .await
}

/// `ContentParticipationCount.create_or_update` for a user who isn't a
/// student in the course: a new row with no unread submissions.
pub async fn create_badge_count(
    pool: &PgPool,
    course: i64,
    user: i64,
    root_account: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    upsert_badge_count(pool, course, user, 0, root_account, now).await
}

/// `ContentParticipationCount.unread_submission_count_for(course, user)` for a
/// student in the course.
pub async fn unread_submission_count(
    pool: &PgPool,
    course: i64,
    user: i64,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar(
        "WITH potential AS (
           SELECT s.id
           FROM public.submissions s
           JOIN public.assignments a ON a.id = s.assignment_id
           JOIN public.post_policies pp ON pp.assignment_id = a.id
           WHERE s.workflow_state <> 'deleted'
             AND (s.workflow_state = 'graded' OR s.excused = true)
             AND s.score IS NOT NULL
             AND s.user_id = $2
             AND a.context_type = 'Course'
             AND a.context_id = $1
             AND a.workflow_state NOT IN ('deleted', 'unpublished')
             AND a.submission_types <> 'not_graded'
             AND (s.posted_at IS NOT NULL OR pp.post_manually IS FALSE)
           UNION
           SELECT s.id
           FROM public.submissions s
           JOIN public.assignments a ON a.id = s.assignment_id
           JOIN public.post_policies pp ON pp.assignment_id = a.id
           JOIN public.submission_comments sc ON sc.submission_id = s.id
           WHERE s.workflow_state <> 'deleted'
             AND s.user_id = $2
             AND a.context_type = 'Course'
             AND a.context_id = $1
             AND a.workflow_state NOT IN ('deleted', 'unpublished')
             AND a.submission_types <> 'not_graded'
             AND (s.posted_at IS NOT NULL OR pp.post_manually IS FALSE)
             AND (sc.hidden IS NULL OR NOT sc.hidden)
             AND NOT sc.draft
             AND sc.provisional_grade_id IS NULL
             AND sc.author_id <> $2
           UNION
           SELECT s.id
           FROM public.submissions s
           JOIN public.assignments a ON a.id = s.assignment_id
           JOIN public.post_policies pp ON pp.assignment_id = a.id
           JOIN public.rubric_assessments ra
             ON ra.artifact_type = 'Submission' AND ra.artifact_id = s.id
           WHERE s.workflow_state <> 'deleted'
             AND s.user_id = $2
             AND a.context_type = 'Course'
             AND a.context_id = $1
             AND a.workflow_state NOT IN ('deleted', 'unpublished')
             AND a.submission_types <> 'not_graded'
             AND (s.posted_at IS NOT NULL OR pp.post_manually IS FALSE)
             AND ra.data IS NOT NULL
         ),
         already_read AS (
           SELECT cp.content_id
           FROM public.content_participations cp
           JOIN potential p ON p.id = cp.content_id
           WHERE cp.content_type = 'Submission'
             AND cp.user_id = $2
           GROUP BY cp.content_id
           HAVING SUM(CASE cp.workflow_state WHEN 'unread' THEN 1 ELSE 0 END) = 0
         )
         SELECT GREATEST(
           (SELECT COUNT(*) FROM potential) - (SELECT COUNT(*) FROM already_read),
           0
         )::int",
    )
    .bind(course)
    .bind(user)
    .fetch_one(pool)
    .await
}

/// Inserts a `Submission` `ContentParticipationCount` row, ignoring conflicts
/// if a concurrent request created it first.
pub async fn upsert_badge_count(
    pool: &PgPool,
    course: i64,
    user: i64,
    unread_count: i32,
    root_account: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO content_participation_counts
           (content_type, context_type, context_id, user_id, unread_count, created_at, updated_at, root_account_id)
         VALUES ('Submission', 'Course', $1, $2, $3, $4, $4, $5)
         ON CONFLICT (context_id, context_type, user_id, content_type) DO NOTHING",
    )
    .bind(scope.stored(course)?)
    .bind(scope.stored(user)?)
    .bind(unread_count)
    .bind(now)
    .bind(scope.stored(root_account)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Updates an existing `Submission` `ContentParticipationCount` row when its
/// cached `unread_count` changes after the 30-minute TTL expires.
pub async fn update_badge_count(
    pool: &PgPool,
    course: i64,
    user: i64,
    unread_count: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course).await?;
    let __res = {
    sqlx::query(
        "UPDATE content_participation_counts
         SET unread_count = $3, updated_at = $4
         WHERE context_type = 'Course' AND context_id = $1
           AND user_id = $2 AND content_type = 'Submission'",
    )
    .bind(scope.stored(course)?)
    .bind(scope.stored(user)?)
    .bind(unread_count)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Account#canvas_authentication?`: an active (non-deleted) `canvas`
/// authentication provider on the root account.
pub async fn has_canvas_auth_provider(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.authentication_providers
           WHERE account_id = $1 AND workflow_state <> 'deleted' AND auth_type = 'canvas'
         )",
    )
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

/// Whether `user_id` has any active `AccountUser` rows in `root_account_id`,
/// its sub-accounts, or `site_admin_id` (`Account#all_account_users_for`).
pub async fn user_has_account_users_in_root(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
    site_admin_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.account_users au
           JOIN public.accounts a ON a.id = au.account_id
           WHERE au.user_id = $1 AND au.workflow_state = 'active'
             AND (au.account_id = $2 OR a.root_account_id = $2
                  OR ($3::bigint IS NOT NULL AND (au.account_id = $3 OR a.root_account_id = $3)))
         )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .bind(site_admin_id)
    .fetch_one(pool)
    .await
}

// These plugins either have tab support above or never supply tabs.
const HANDLED_TAB_PLUGINS: &[&str] = &[
    "etherpad", "google_drive", "wimba", "big_blue_button", "grade_export",
    "canvadocs", "account_reports", "app_center", "learnplatform",
    "asset_user_access_logs",
];

/// LTI 2 navigation handlers (`Lti::MessageHandler.lti_apps_tabs`), LTI
/// conference selection placements, or an enabled plugin setting outside the
/// ported/non-tab plugins: tabs the port doesn't build.
pub async fn unported_tab_sources(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
                  SELECT 1 FROM public.lti_message_handlers mh
                  JOIN public.lti_resource_placements rp ON rp.message_handler_id = mh.id
                  WHERE rp.placement IN ('course_navigation', 'account_navigation')
                )
             OR EXISTS (SELECT 1 FROM public.context_external_tool_placements
                        WHERE placement_type = 'conference_selection')
             OR EXISTS (SELECT 1 FROM public.plugin_settings
                        WHERE disabled IS NOT TRUE
                          AND name <> ALL($1::text[]))",
    )
    .bind(HANDLED_TAB_PLUGINS)
    .fetch_one(pool)
    .await
}

/// `Lti::ContextToolFinder.new(root_account, type: :global_navigation)
/// .all_tools_scope_union.to_unsorted_array`, with the SQL Rails issues and no
/// `ORDER BY`, so Postgres returns the rows in the order Rails reads them.
/// `deployments`: under `lti_registrations_next`, the 1.3 tools an available
/// context control keeps (`filter_by_unavailable_context_controls`).
pub async fn global_navigation_tools(
    pool: &PgPool,
    root: i64,
    deployments: Option<&[i64]>,
) -> Result<Vec<NavTool>, sqlx::Error> {
    let filter = match deployments {
        None => String::new(),
        Some([]) => r#" AND (1=0 OR "context_external_tools"."lti_version" = '1.1')"#.to_string(),
        Some(ids) => {
            let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
            format!(
                r#" AND ("context_external_tools"."id" IN ({}) OR "context_external_tools"."lti_version" = '1.1')"#,
                ids.join(", ")
            )
        }
    };
    let sql = format!(
        r#"SELECT "context_external_tools".id, "context_external_tools".context_type, "context_external_tools".context_id,
                  "context_external_tools".name, "context_external_tools".settings, "context_external_tools".lti_version,
                  "context_external_tools".developer_key_id, "context_external_tools".tool_id, "context_external_tools".domain,
                  ARRAY['global_navigation']::text[] AS placements
           FROM "public"."context_external_tools"
           WHERE "context_external_tools"."context_type" = 'Account' AND "context_external_tools"."context_id" = {root}
             AND "context_external_tools"."workflow_state" NOT IN ('deleted', 'disabled')
             AND EXISTS (SELECT "context_external_tool_placements".* FROM "public"."context_external_tool_placements"
                         WHERE "context_external_tool_placements"."placement_type" = 'global_navigation'
                           AND (context_external_tools.id = context_external_tool_placements.context_external_tool_id)){filter}"#
    );
    sqlx::query_as(&sql).fetch_all(pool).await
}

/// `"admin"` in `User#roles(root_account, true)`: an active `AccountUser` on
/// an active account under the root or site admin
/// (`Account#all_account_users_for`).
pub async fn admin_role(pool: &PgPool, user: i64, root: i64, site_admin: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.account_users au JOIN public.accounts a ON a.id = au.account_id
           WHERE au.user_id = $1 AND au.workflow_state <> 'deleted' AND a.workflow_state = 'active'
             AND (a.root_account_id IN ($2, $3) OR au.account_id IN ($2, $3))
         )",
    )
    .bind(user)
    .bind(root)
    .bind(site_admin)
    .fetch_one(pool)
    .await
}

/// `Lti::MessageHandler.lti_apps_tabs(context, [placement])`: basic launch
/// handlers with the placement, of the context's active tool proxies, as
/// `(message handler id, resource handler name)`, sorted by id.
pub async fn lti2_nav_apps(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
    placement: &str,
    exclude_migrated: bool,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    lti2_launch_apps(pool, context_type, context_id, account_chain, placement, false).await
}

/// AppLaunchCollator.message_handlers_for can exclude migrated tools.
pub async fn lti2_launch_apps(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
    placement: &str,
    exclude_migrated: bool,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    // `ToolProxy.find_active_proxies_for_context`: the closest binding (the
    // context, then its account chain) decides
    sqlx::query_as(
        "WITH ctx(context_type, context_id, ordering) AS (
           SELECT $1::text, $2::bigint, 0
           UNION ALL SELECT 'Account', a, i::int - 1 FROM unnest($3::bigint[]) WITH ORDINALITY AS u(a, i)
         ), bindings AS (
           SELECT DISTINCT ON (b.tool_proxy_id) b.tool_proxy_id, b.enabled
           FROM public.lti_tool_proxy_bindings b
           JOIN ctx ON ctx.context_type = b.context_type AND ctx.context_id = b.context_id
           ORDER BY b.tool_proxy_id, ctx.ordering
         )
         SELECT mh.id, rh.name FROM public.lti_message_handlers mh
         JOIN public.lti_resource_handlers rh ON rh.id = mh.resource_handler_id
         JOIN public.lti_tool_proxies tp ON tp.id = rh.tool_proxy_id AND tp.workflow_state = 'active'
         JOIN bindings ON bindings.tool_proxy_id = tp.id AND bindings.enabled
         WHERE mh.message_type = 'basic-lti-launch-request'
           AND (NOT $5 OR tp.migrated_to_context_external_tool_id IS NULL)
           AND EXISTS (SELECT 1 FROM public.lti_resource_placements rp
                       WHERE rp.message_handler_id = mh.id AND rp.placement = $4)
         ORDER BY mh.id",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(account_chain)
    .bind(placement)
    .bind(exclude_migrated)
    .fetch_all(pool)
    .await
}

/// What the page shell still can't list for one context: `conference_selection`
/// tools in the chain when `conference_lti` (the site admin's
/// `conference_selection_lti_placement` adds them to the Conferences tab), and
/// plugin settings this port doesn't read.
pub async fn unported_tab_sources_for(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
    conference_lti: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH ctx(context_type, context_id) AS (
           SELECT $1::text, $2::bigint
           UNION ALL SELECT 'Account', a FROM unnest($3::bigint[]) AS u(a)
         )
         SELECT ($4 AND EXISTS (
                  SELECT 1 FROM public.context_external_tools t
                  JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
                  JOIN ctx ON ctx.context_type = t.context_type AND ctx.context_id = t.context_id
                  WHERE p.placement_type = 'conference_selection'
                    AND t.workflow_state NOT IN ('deleted', 'disabled')
                ))
             OR EXISTS (SELECT 1 FROM public.plugin_settings
                        WHERE disabled IS NOT TRUE
                          AND name <> ALL($5::text[]))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(account_chain)
    .bind(conference_lti)
    .bind(HANDLED_TAB_PLUGINS)
    .fetch_one(pool)
    .await
}

/// `Course#exceeds_accessibility_scan_limit?`'s total: pages, scannable
/// assignments, discussions and announcements.
pub async fn accessibility_resource_count(pool: &PgPool, course: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           (SELECT count(*) FROM public.wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted')
         + (SELECT count(*) FROM public.assignments a WHERE a.context_type = 'Course' AND a.context_id = $1
              AND a.workflow_state <> 'deleted' AND a.submission_types <> 'online_quiz'
              AND NOT EXISTS (SELECT 1 FROM public.content_tags ct JOIN public.context_external_tools t
                                ON ct.content_type = 'ContextExternalTool' AND t.id = ct.content_id
                              WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id AND t.tool_id = 'Quizzes 2'))
         + (SELECT count(*) FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND type IS NULL AND assignment_id IS NULL)
         + (SELECT count(*) FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND type = 'Announcement')",
    )
    .bind(course)
    .fetch_one(pool)
    .await
}

/// The `groups` columns a group page shell and group HTML views read.
#[derive(Clone, Debug, FromRow)]
pub struct NavGroup {
    pub id: i64,
    pub name: Option<String>,
    pub description: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub group_category_id: Option<i64>,
    pub workflow_state: String,
    pub join_level: Option<String>,
    pub is_public: Option<bool>,
    pub non_collaborative: bool,
    pub leader_id: Option<i64>,
    pub max_membership: Option<i32>,
    pub wiki_id: Option<i64>,
    pub storage_quota: Option<i64>,
    pub uuid: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub default_view: Option<String>,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub avatar_attachment_id: Option<i64>,
}

pub async fn group(pool: &PgPool, id: i64) -> Result<Option<NavGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, description, context_type, context_id, account_id, root_account_id,
                group_category_id, workflow_state, join_level, is_public, non_collaborative,
                leader_id, max_membership, wiki_id, storage_quota, uuid, created_at, updated_at,
                default_view, sis_source_id, sis_batch_id, avatar_attachment_id
         FROM public.groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Enabled collaboration and conference plugins for `Group#tabs_available` and
/// `AvailableSectionTabs`.
#[derive(Clone, Copy, Debug, Default, FromRow)]
pub struct GroupContent {
    pub has_collaborations: bool,
    pub wimba_plugin: bool,
    pub bbb_plugin: bool,
    /// Set by the page after checking conference_selection_lti_placement
    /// and the tool's deployment. The label uses plugins only.
    #[sqlx(default)]
    pub conference_lti: bool,
}

impl GroupContent {
    pub fn has_conference_plugin(&self) -> bool {
        self.bbb_plugin || self.wimba_plugin
    }

    /// `WebConference.conference_tab_name` (`Canvas::Plugin.all_for_tag` sorts by id: `big_blue_button` before `wimba`).
    pub fn conference_tab_name(&self) -> &'static str {
        match (self.bbb_plugin, self.wimba_plugin) {
            (true, true) => "BigBlueButton Wimba",
            (true, false) => "BigBlueButton",
            (false, true) => "Wimba",
            (false, false) => "Conferences",
        }
    }
}

pub async fn group_content(
    pool: &PgPool,
    group_id: i64,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
) -> Result<GroupContent, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           (EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name IN ('etherpad', 'google_drive'))
            OR EXISTS (SELECT 1 FROM public.context_external_tools t
                       JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
                       WHERE p.placement_type = 'collaboration' AND t.workflow_state NOT IN ('deleted', 'disabled')
                         AND ((t.context_type = 'Group' AND t.context_id = $1)
                              OR (t.context_type = 'Course' AND $2 = 'Course' AND t.context_id = $3)
                              OR (t.context_type = 'Account' AND t.context_id = ANY($4))))) AS has_collaborations,
           EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name = 'wimba') AS wimba_plugin,
           EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE AND name = 'big_blue_button') AS bbb_plugin",
    )
    .bind(group_id)
    .bind(context_type)
    .bind(context_id)
    .bind(account_chain)
    .fetch_one(pool)
    .await
}

/// Active groups in a `GroupCategory` for `ApplicationController#group_information`.
pub async fn group_category_active_groups(
    pool: &PgPool,
    group_category_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM public.groups
         WHERE group_category_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(group_category_id)
    .fetch_all(pool)
    .await
}

/// Whether `user` has any `group_memberships` row for `group_id` (matching
/// `get_context`'s `@context_membership = @context.group_memberships.where(user_id: @current_user).first`).
pub async fn user_has_group_membership_row(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.group_memberships WHERE group_id = $1 AND user_id = $2)",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `BrandAccountChainResolver#associated_accounts`: the user's
/// `user_account_associations` accounts in `root`, as `(id, parent_account_id)`.
pub async fn brand_associated_accounts(pool: &PgPool, user_id: i64, root: i64) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.parent_account_id FROM public.user_account_associations ua
         JOIN public.accounts a ON a.id = ua.account_id
         WHERE ua.user_id = $1 AND (a.id = $2 OR a.root_account_id = $2)
         ORDER BY ua.depth, a.id",
    )
    .bind(user_id)
    .bind(root)
    .fetch_all(pool)
    .await
}

/// `BrandAccountChainResolver#enrollment_account_ids`:
/// `root.all_enrollments.current.where(user_id:)` course accounts.
pub async fn brand_enrollment_account_ids(pool: &PgPool, user_id: i64, root: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT c.account_id FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.root_account_id = $2 AND e.user_id = $1
           AND e.workflow_state = 'active'
           AND (c.workflow_state = 'available'
                OR c.workflow_state IN ('created', 'claimed')
                   AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(user_id)
    .bind(root)
    .fetch_all(pool)
    .await
}

/// `Lti::ContextControl.deployment_ids_for_context`: for each deployment,
/// the active control nearest the context (longest of `paths`), kept when
/// it is `available`.
pub async fn available_deployment_ids(pool: &PgPool, paths: &[String]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT deployment_id FROM (
             SELECT DISTINCT ON (deployment_id) deployment_id, available
             FROM public.lti_context_controls
             WHERE workflow_state NOT IN ('deleted', 'deleted_with_context') AND path = ANY($1)
             ORDER BY deployment_id, LENGTH(path) DESC
         ) nearest WHERE available",
    )
    .bind(paths)
    .fetch_all(pool)
    .await
}

/// Whether the tool's developer key grants one of
/// `TokenScopes::LTI_POSTMESSAGE_SCOPES` (`external_tool_display_hash` then
/// adds `LTI_TOOL_SCOPES` to the page's `js_env`).
pub async fn developer_key_has_postmessage_scope(pool: &PgPool, developer_key_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.developer_keys
          WHERE id = $1 AND scopes LIKE '%https://canvas.instructure.com/lti/page_content/show%')",
    )
    .bind(developer_key_id)
    .fetch_one(pool)
    .await
}

/// `Csp::Domain.domains_for_account`: the account's active CSP domains.
pub async fn csp_domains(pool: &PgPool, account_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT domain FROM public.csp_domains WHERE account_id = $1 AND workflow_state = 'active' ORDER BY domain")
        .bind(account_id)
        .fetch_all(pool)
        .await
}

/// Active tools in a context, as `(lti_version, domain, url)`, for
/// `Csp::Domain.domains_for_tool`.
pub async fn csp_tools(pool: &PgPool, context_type: &str, context_ids: &[i64]) -> Result<Vec<(i64, String, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, lti_version, domain, url FROM public.context_external_tools
         WHERE context_type = $1 AND context_id = ANY($2) AND workflow_state NOT IN ('deleted', 'disabled')",
    )
    .bind(context_type)
    .bind(context_ids)
    .fetch_all(pool)
    .await
}

/// `accounts.settings` and `courses.settings` YAML for the CSP checks.
pub async fn settings_yaml(pool: &PgPool, table: &str, id: i64) -> Result<Option<String>, sqlx::Error> {
    let sql = match table {
        "courses" => "SELECT settings FROM public.courses WHERE id = $1",
        _ => "SELECT settings FROM public.accounts WHERE id = $1",
    };
    let v: Option<Option<String>> = sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await?;
    Ok(v.flatten())
}

/// `courses.account_id`.
pub async fn course_account_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT account_id FROM public.courses WHERE id = $1").bind(course_id).fetch_optional(pool).await
}

/// NavMenuLinkTabs.account_tabs / user_tabs. An account link is
/// inherited by descendants and ordered by account then link id.
pub async fn account_menu_links(
    pool: &PgPool, account_ids: &[i64], user_nav: bool,
) -> Result<Vec<(i64, String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, label, url FROM public.nav_menu_links
          WHERE workflow_state = 'active' AND account_id = ANY($1)
            AND CASE WHEN $2 THEN user_nav ELSE account_nav END
          ORDER BY account_id, id",
    )
    .bind(account_ids)
    .bind(user_nav)
    .fetch_all(pool)
    .await
}
