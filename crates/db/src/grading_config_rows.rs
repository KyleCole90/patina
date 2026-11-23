//! The tables the grading-config routes read and write: `grading_standards`,
//! `grading_periods`, `grading_period_groups`, and the course and account
//! columns their controllers read. Each query mirrors the SQL Rails sends, so
//! rows with equal sort keys come back in the same order.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

#[derive(Clone, Debug, FromRow)]
pub struct Course {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub grading_standard_id: Option<i64>,
    pub locale: Option<String>,
}

pub async fn course(pool: &PgPool, id: i64) -> Result<Option<Course>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, account_id, root_account_id, enrollment_term_id,
                grading_standard_id, locale
         FROM public.courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Account {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub default_locale: Option<String>,
}

impl Account {
    /// `Account#root_account?`
    pub fn is_root(&self) -> bool {
        self.root_account_id.is_none_or(|r| r == 0 || r == self.id)
    }

    /// `Account#resolved_root_account_id`
    pub fn root_id(&self) -> i64 {
        if self.is_root() { self.id } else { self.root_account_id.unwrap_or(self.id) }
    }
}

const ACCOUNT_COLS: &str =
    "id, name, workflow_state, parent_account_id, root_account_id, grading_standard_id, default_locale";

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ACCOUNT_COLS} FROM public.accounts WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Account#account_chain`: the account, then each parent up to its root.
pub async fn account_chain(pool: &PgPool, id: i64) -> Result<Vec<Account>, sqlx::Error> {
    sqlx::query_as(&format!(
        "WITH RECURSIVE chain AS (
           SELECT {ACCOUNT_COLS}, 0 AS depth FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.name, a.workflow_state, a.parent_account_id, a.root_account_id,
                  a.grading_standard_id, a.default_locale, chain.depth + 1
           FROM public.accounts a JOIN chain ON a.id = chain.parent_account_id
         )
         SELECT {ACCOUNT_COLS} FROM chain ORDER BY depth"
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Standard {
    pub id: i64,
    pub title: Option<String>,
    /// `serialize :data`: Psych YAML, an array of `[name, lower_bound]` pairs.
    pub data: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: Option<i64>,
    pub usage_count: Option<i32>,
    pub context_code: Option<String>,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub version: Option<i32>,
    pub root_account_id: Option<i64>,
    pub points_based: bool,
    /// `numeric(5,2)`, exact in an f64 at two decimals.
    pub scaling_factor: f64,
}

const STANDARD_COLS: &str = "id, title, data, context_id, context_type, created_at, updated_at, \
    user_id, usage_count, context_code, workflow_state, migration_id, version, root_account_id, \
    points_based, scaling_factor::float8 AS scaling_factor";

/// `.sorted.limit(100)`
const SORTED: &str =
    " ORDER BY usage_count >= 3 DESC, (title COLLATE \"public\".\"und-u-kn-true\") LIMIT 100";

/// Which `workflow_state`s a scope keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum States {
    /// `GradingStandard.active`
    Active,
    /// `GradingStandard.non_deleted`
    NonDeleted,
    /// `GradingStandard.archived`
    Archived,
}

impl States {
    fn sql(self) -> &'static str {
        match self {
            States::Active => "(grading_standards.workflow_state = 'active')",
            States::NonDeleted => "\"grading_standards\".\"workflow_state\" != 'deleted'",
            States::Archived => "(grading_standards.workflow_state = 'archived')",
        }
    }
}

/// How a `GradingStandard.for` scope picks its rows.
#[derive(Clone, Debug)]
pub enum Scope {
    /// `scope.for_context(context)`: `context_code IN (...)`.
    Codes(States, Vec<String>),
    /// `scope.where(context_type:, context_id:)`.
    Context(States, &'static str, i64),
    /// `GradingStandard.where(id: ids)`.
    Ids(Vec<i64>),
}

fn push_scope(q: &mut QueryBuilder<'_, Postgres>, scope: &Scope) {
    match scope {
        Scope::Codes(states, codes) => {
            q.push(states.sql()).push(" AND \"grading_standards\".\"context_code\" = ANY(");
            q.push_bind(codes.clone()).push(")");
        }
        Scope::Context(states, ty, id) => {
            q.push(states.sql()).push(" AND \"grading_standards\".\"context_type\" = ");
            q.push_bind(*ty).push(" AND \"grading_standards\".\"context_id\" = ");
            q.push_bind(*id);
        }
        Scope::Ids(ids) => {
            q.push("\"grading_standards\".\"id\" = ANY(").push_bind(ids.clone()).push(")");
        }
    }
}

/// The scope's rows, unordered (`pluck`, `find`).
pub async fn standards(pool: &PgPool, scope: &Scope) -> Result<Vec<Standard>, sqlx::Error> {
    let mut q = QueryBuilder::new(format!("SELECT {STANDARD_COLS} FROM public.grading_standards WHERE "));
    push_scope(&mut q, scope);
    q.build_query_as().fetch_all(pool).await
}

/// `scope.sorted.limit(100)`
pub async fn standards_sorted(pool: &PgPool, scope: &Scope) -> Result<Vec<Standard>, sqlx::Error> {
    let mut q = QueryBuilder::new(format!("SELECT {STANDARD_COLS} FROM public.grading_standards WHERE "));
    push_scope(&mut q, scope);
    q.push(SORTED);
    q.build_query_as().fetch_all(pool).await
}

/// `context.grading_standards` (`has_many`, deleted ones left out), in heap order.
pub async fn context_standards(pool: &PgPool, ty: &str, id: i64) -> Result<Vec<Standard>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {STANDARD_COLS} FROM public.grading_standards
         WHERE context_id = $1 AND context_type = $2 AND (workflow_state<>'deleted')"
    ))
    .bind(id)
    .bind(ty)
    .fetch_all(pool)
    .await
}

pub async fn standard(pool: &PgPool, id: i64) -> Result<Option<Standard>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {STANDARD_COLS} FROM public.grading_standards WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `assignments.active.joins(:submissions).where("submissions.workflow_state='graded'").exists?`
pub async fn graded_assignment(pool: &PgPool, standard: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.assignments
           JOIN public.submissions ON submissions.assignment_id = assignments.id
             AND (submissions.workflow_state <> 'deleted')
         WHERE assignments.type = 'Assignment' AND assignments.grading_standard_id = $1
           AND assignments.workflow_state != 'deleted' AND (submissions.workflow_state='graded'))",
    )
    .bind(standard)
    .fetch_one(pool)
    .await
}

/// `accounts.active.any?`
pub async fn default_for_an_account(pool: &PgPool, standard: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.accounts
         WHERE grading_standard_id = $1 AND (accounts.workflow_state<>'deleted'))",
    )
    .bind(standard)
    .fetch_one(pool)
    .await
}

/// `courses.active.not_completed.any?`
pub async fn default_for_a_live_course(
    pool: &PgPool,
    standard: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.courses
           JOIN public.enrollment_terms ON enrollment_terms.id = courses.enrollment_term_id
         WHERE courses.grading_standard_id = $1 AND courses.workflow_state != 'deleted'
           AND (courses.workflow_state<>'completed'
             AND (courses.conclude_at IS NULL OR courses.conclude_at>=$2)
             AND (courses.conclude_at IS NOT NULL OR enrollment_terms.end_at IS NULL
                  OR enrollment_terms.end_at>=$2)))",
    )
    .bind(standard)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// `assignments.active.count`, the `usage_count` `before_save` writes.
pub async fn active_assignment_count(pool: &PgPool, standard: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.assignments
         WHERE type = 'Assignment' AND grading_standard_id = $1 AND workflow_state != 'deleted'",
    )
    .bind(standard)
    .fetch_one(pool)
    .await
}

/// An assignment of a course, as `course.assignments.find(id)` reads it.
#[derive(Clone, Debug, FromRow)]
pub struct Assignment {
    pub id: i64,
    pub grading_standard_id: Option<i64>,
}

pub async fn course_assignment(pool: &PgPool, course: i64, id: i64) -> Result<Option<Assignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, grading_standard_id FROM public.assignments
         WHERE type = 'Assignment' AND context_id = $1 AND context_type = 'Course' AND id = $2",
    )
    .bind(course)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The columns of a new or changed grading standard that a save writes.
#[derive(Clone, Debug)]
pub struct StandardWrite {
    pub title: Option<String>,
    pub data: String,
    pub context_id: i64,
    pub context_type: &'static str,
    pub user_id: Option<i64>,
    pub usage_count: i64,
    pub context_code: String,
    pub workflow_state: String,
    pub version: i32,
    pub root_account_id: Option<i64>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

/// `INSERT` as `GradingStandard#save` on a new record does it.
pub async fn insert_standard(pool: &PgPool, w: &StandardWrite, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.grading_standards
           (title, data, context_id, context_type, created_at, updated_at, user_id, usage_count,
            context_code, workflow_state, version, root_account_id, points_based, scaling_factor)
         VALUES ($1, $2, $3, $4, $5, $5, $6, $7, $8, $9, $10, $11, $12, $13::numeric(5,2))
         RETURNING id",
    )
    .bind(&w.title)
    .bind(&w.data)
    .bind(w.context_id)
    .bind(w.context_type)
    .bind(now)
    .bind(w.user_id)
    .bind(w.usage_count as i32)
    .bind(&w.context_code)
    .bind(&w.workflow_state)
    .bind(w.version)
    .bind(w.root_account_id)
    .bind(w.points_based)
    .bind(w.scaling_factor)
    .fetch_one(pool)
    .await
}

/// `UPDATE` of every column a grading standard save can change.
pub async fn update_standard(pool: &PgPool, id: i64, w: &StandardWrite, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.grading_standards
         SET title = $2, data = $3, updated_at = $4, user_id = $5, usage_count = $6,
             context_code = $7, workflow_state = $8, version = $9, points_based = $10,
             scaling_factor = $11::numeric(5,2)
         WHERE id = $1",
    )
    .bind(id)
    .bind(&w.title)
    .bind(&w.data)
    .bind(now)
    .bind(w.user_id)
    .bind(w.usage_count as i32)
    .bind(&w.context_code)
    .bind(&w.workflow_state)
    .bind(w.version)
    .bind(w.points_based)
    .bind(w.scaling_factor)
    .execute(pool)
    .await
    .map(drop)
}

#[derive(Clone, Debug, FromRow)]
pub struct Period {
    pub id: i64,
    pub weight: Option<f64>,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
    pub title: Option<String>,
    pub workflow_state: String,
    pub grading_period_group_id: i64,
    pub close_date: Option<NaiveDateTime>,
}

const PERIOD_COLS: &str = "grading_periods.id, grading_periods.weight, grading_periods.start_date, \
    grading_periods.end_date, grading_periods.title, grading_periods.workflow_state, \
    grading_periods.grading_period_group_id, grading_periods.close_date";

/// Whose periods: a course's own groups, one group, or a root account's groups.
#[derive(Clone, Copy, Debug)]
pub enum PeriodsOf {
    /// `course.grading_periods`
    Course(i64),
    /// `term.grading_periods` (through its group) and `group.grading_periods`
    Group(i64),
    /// `account.grading_periods`
    Account(i64),
}

/// `<owner>.grading_periods.active`, with `ORDER BY start_date` when `ordered`.
pub async fn active_periods(pool: &PgPool, of: PeriodsOf, ordered: bool) -> Result<Vec<Period>, sqlx::Error> {
    let (column, id) = match of {
        PeriodsOf::Course(id) => ("course_id", id),
        PeriodsOf::Group(id) => ("id", id),
        PeriodsOf::Account(id) => ("account_id", id),
    };
    let order = if ordered { " ORDER BY grading_periods.start_date ASC" } else { "" };
    sqlx::query_as(&format!(
        "SELECT {PERIOD_COLS} FROM public.grading_periods
           INNER JOIN public.grading_period_groups
             ON grading_periods.grading_period_group_id = grading_period_groups.id
         WHERE grading_period_groups.{column} = $1 AND grading_periods.workflow_state = 'active'{order}"
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

/// `group.grading_periods.active`, unordered, as the set serializer reads them.
pub async fn group_active_periods(pool: &PgPool, group: i64) -> Result<Vec<Period>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {PERIOD_COLS} FROM public.grading_periods
         WHERE grading_periods.grading_period_group_id = $1 AND grading_periods.workflow_state = 'active'"
    ))
    .bind(group)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Group {
    pub id: i64,
    pub course_id: Option<i64>,
    pub account_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub workflow_state: String,
    pub title: Option<String>,
    pub weighted: Option<bool>,
    pub display_totals_for_all_grading_periods: bool,
}

const GROUP_COLS: &str = "id, course_id, account_id, created_at, workflow_state, title, weighted, \
    display_totals_for_all_grading_periods";

pub async fn group(pool: &PgPool, id: i64) -> Result<Option<Group>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {GROUP_COLS} FROM public.grading_period_groups WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `root_account.grading_period_groups.active.order(:id)`
pub async fn account_groups(pool: &PgPool, account: i64) -> Result<Vec<Group>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.grading_period_groups
         WHERE account_id = $1 AND workflow_state = 'active' ORDER BY id ASC"
    ))
    .bind(account)
    .fetch_all(pool)
    .await
}

/// `enrollment_terms.grading_period_group_id` of a term.
pub async fn term_group(pool: &PgPool, term: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT grading_period_group_id FROM public.enrollment_terms WHERE id = $1")
        .bind(term)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `name` of a course, account, or user row (`context.name`, `user.name`).
pub async fn name_of(pool: &PgPool, table: &str, id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    let table = match table {
        "Course" => "courses",
        "Account" => "accounts",
        _ => "users",
    };
    sqlx::query_scalar(&format!("SELECT name FROM public.{table} WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `has_many :accounts, dependent: :nullify`, as `GradingStandard#destroy` runs it.
pub async fn nullify_account_defaults(pool: &PgPool, standard: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.accounts SET grading_standard_id = NULL WHERE grading_standard_id = $1")
        .bind(standard)
        .execute(pool)
        .await
        .map(drop)
}

/// `course.grading_period_groups.any? { workflow_state == 'active' }`
pub async fn course_has_active_group(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.grading_period_groups
         WHERE course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// The active `grading_period_group` linked from an enrollment term, if any.
pub async fn term_active_group(pool: &PgPool, term_id: i64) -> Result<Option<Group>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT g.id, g.course_id, g.account_id, g.created_at, g.workflow_state, g.title,
                g.weighted, g.display_totals_for_all_grading_periods
         FROM public.enrollment_terms et
           JOIN public.grading_period_groups g ON g.id = et.grading_period_group_id
         WHERE et.id = $1 AND g.workflow_state = 'active'"
    ))
    .bind(term_id)
    .fetch_optional(pool)
    .await
}

pub async fn group_active(pool: &PgPool, id: i64) -> Result<Option<Group>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.grading_period_groups WHERE id = $1 AND workflow_state = 'active'"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn group_term_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.enrollment_terms WHERE grading_period_group_id = $1")
        .bind(group_id)
        .fetch_all(pool)
        .await
}

/// Active enrollment terms in `root_account_id` matching `ids`.
pub async fn active_terms_in_account(pool: &PgPool, root_account_id: i64, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms
         WHERE root_account_id = $1 AND workflow_state != 'deleted' AND id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// True if any non-deleted course lives in any of `term_ids`.
pub async fn terms_have_active_courses(pool: &PgPool, term_ids: &[i64]) -> Result<bool, sqlx::Error> {
    if term_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.courses
         WHERE enrollment_term_id = ANY($1) AND workflow_state != 'deleted')",
    )
    .bind(term_ids)
    .fetch_one(pool)
    .await
}

/// True if a course has active student enrollments, assignments, or scores that
/// would require `recompute_student_scores` or `SubmissionLifecycleManager`.
pub async fn course_has_score_deps(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1 AND workflow_state != 'deleted'
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
         ) OR EXISTS (
           SELECT 1 FROM public.assignments
           WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted'
         ) OR EXISTS (
           SELECT 1 FROM public.submissions
           WHERE course_id = $1 AND workflow_state != 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn group_has_scores(pool: &PgPool, group_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.scores s
             JOIN public.grading_periods gp ON gp.id = s.grading_period_id
           WHERE gp.grading_period_group_id = $1 AND gp.workflow_state = 'active'
             AND s.workflow_state = 'active'
         )",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await
}

pub async fn period_has_scores(pool: &PgPool, period_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.scores
           WHERE grading_period_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(period_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_group(
    conn: &mut sqlx::PgConnection,
    account_id: i64,
    title: Option<&str>,
    weighted: Option<bool>,
    display_totals: bool,
    now: NaiveDateTime,
) -> Result<Group, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO public.grading_period_groups
           (account_id, root_account_id, title, weighted, display_totals_for_all_grading_periods,
            workflow_state, created_at, updated_at)
         VALUES ($1, $1, $2, $3, $4, 'active', $5, $5)
         RETURNING {GROUP_COLS}"
    ))
    .bind(account_id)
    .bind(title)
    .bind(weighted)
    .bind(display_totals)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_group(
    conn: &mut sqlx::PgConnection,
    id: i64,
    title: Option<&str>,
    weighted: Option<bool>,
    display_totals: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.grading_period_groups
         SET title = $2, weighted = $3, display_totals_for_all_grading_periods = $4, updated_at = $5
         WHERE id = $1",
    )
    .bind(id)
    .bind(title)
    .bind(weighted)
    .bind(display_totals)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn set_group_terms(
    conn: &mut sqlx::PgConnection,
    group_id: i64,
    removed: &[i64],
    added: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if !removed.is_empty() {
        sqlx::query(
            "UPDATE public.enrollment_terms
             SET grading_period_group_id = NULL, updated_at = $2
             WHERE id = ANY($1) AND grading_period_group_id = $3",
        )
        .bind(removed)
        .bind(now)
        .bind(group_id)
        .execute(&mut *conn)
        .await?;
    }
    if !added.is_empty() {
        sqlx::query(
            "UPDATE public.enrollment_terms
             SET grading_period_group_id = $1, updated_at = $2
             WHERE id = ANY($3)",
        )
        .bind(group_id)
        .bind(now)
        .bind(added)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn soft_delete_group(conn: &mut sqlx::PgConnection, group_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.grading_period_groups SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(group_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE public.grading_periods
         SET workflow_state = 'deleted', updated_at = $2
         WHERE grading_period_group_id = $1 AND workflow_state = 'active'",
    )
    .bind(group_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE public.enrollment_terms
         SET grading_period_group_id = NULL, updated_at = $2
         WHERE grading_period_group_id = $1",
    )
    .bind(group_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn insert_period(
    conn: &mut sqlx::PgConnection,
    group_id: i64,
    root_account_id: Option<i64>,
    title: &str,
    start_date: NaiveDateTime,
    end_date: NaiveDateTime,
    close_date: NaiveDateTime,
    weight: Option<f64>,
    now: NaiveDateTime,
) -> Result<Period, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO public.grading_periods
           (grading_period_group_id, root_account_id, title, start_date, end_date, close_date,
            weight, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, $8)
         RETURNING {PERIOD_COLS}"
    ))
    .bind(group_id)
    .bind(root_account_id)
    .bind(title)
    .bind(start_date)
    .bind(end_date)
    .bind(close_date)
    .bind(weight)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_period(
    conn: &mut sqlx::PgConnection,
    id: i64,
    title: Option<&str>,
    start_date: NaiveDateTime,
    end_date: NaiveDateTime,
    close_date: NaiveDateTime,
    weight: Option<f64>,
    now: NaiveDateTime,
) -> Result<Period, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE public.grading_periods
         SET title = $2, start_date = $3, end_date = $4, close_date = $5, weight = $6, updated_at = $7
         WHERE id = $1
         RETURNING {PERIOD_COLS}"
    ))
    .bind(id)
    .bind(title)
    .bind(start_date)
    .bind(end_date)
    .bind(close_date)
    .bind(weight)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn soft_delete_period(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.grading_periods SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn group_root_account_id(pool: &PgPool, group_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM public.grading_period_groups WHERE id = $1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Active `enrollment_terms` linked to `group_id` (`enrollment_terms.active`).
pub async fn group_active_term_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms
         WHERE grading_period_group_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// `courses_to_recompute.find_ids_in_ranges(batch_size: 1000)` on an `EnrollmentTerm`.
pub async fn active_course_id_ranges(
    pool: &PgPool,
    term_id: i64,
    batch_size: usize,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.courses
         WHERE enrollment_term_id = $1 AND workflow_state != 'deleted'
         ORDER BY id ASC",
    )
    .bind(term_id)
    .fetch_all(pool)
    .await?;
    Ok(ids
        .chunks(batch_size.max(1))
        .map(|chunk| (chunk[0], *chunk.last().expect("non-empty chunk")))
        .collect())
}

/// Active `AbstractAssignment` ids in `course_id`, plus the subset that are
/// auditable (`anonymous_grading = TRUE OR moderated_grading = TRUE`).
pub async fn course_active_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Vec<i64>, Vec<i64>), sqlx::Error> {
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, (COALESCE(anonymous_grading, FALSE) OR COALESCE(moderated_grading, FALSE)) AS auditable
         FROM public.assignments
         WHERE workflow_state != 'deleted' AND context_type = 'Course' AND context_id = $1
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut all = Vec::with_capacity(rows.len());
    let mut auditable = Vec::new();
    for (id, is_auditable) in rows {
        all.push(id);
        if is_auditable {
            auditable.push(id);
        }
    }
    Ok((all, auditable))
}

/// `GradingPeriod#destroy_scores`: soft-delete active scores for a deleted period.
pub async fn soft_delete_period_scores(
    conn: &mut sqlx::PgConnection,
    period_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.scores SET workflow_state = 'deleted'
         WHERE grading_period_id = $1 AND workflow_state = 'active'",
    )
    .bind(period_id)
    .execute(conn)
    .await
    .map(drop)
}

/// Soft-delete only the `grading_period_groups` row, leaving its periods, scores,
/// and term links intact for `GradingPeriodGroup#cleanup_associations_and_recompute_scores`.
pub async fn soft_delete_group_only(
    conn: &mut sqlx::PgConnection,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.grading_period_groups SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(group_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn course_root_account_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}
