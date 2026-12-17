//! The default AccountReports activity exports, with term and option filtering.
use super::{Result, row};
use canvas_jobs::chrono::NaiveDateTime;
use canvas_web_core::i18n;
use sqlx::PgPool;

const ACCESS: &str =
    "SELECT ARRAY[u.id::text,p.sis_user_id,u.sortable_name,NULL,p.current_login_ip::text],ARRAY[p.last_request_at]
    FROM pseudonyms p JOIN users u ON u.id=p.user_id
    WHERE p.account_id=$1 AND ($5 OR p.workflow_state<>'deleted')
     AND (($3::bigint IS NULL AND $4::bigint IS NULL) OR EXISTS(SELECT FROM enrollments e JOIN courses c ON c.id=e.course_id
       WHERE e.user_id=u.id AND e.root_account_id=$1 AND ($5 OR e.workflow_state<>'deleted')
       AND CASE WHEN $4 IS NOT NULL THEN c.id=$4 ELSE c.enrollment_term_id=$3 END)) AND ($1=$2 OR EXISTS(
      SELECT FROM user_account_associations ua WHERE ua.account_id=$2 AND ua.user_id=u.id))
    ORDER BY p.id";

const ENROLLMENT: &str =
    "SELECT ARRAY[u.id::text,u.sortable_name,NULL],ARRAY[max(e.last_activity_at)]
    FROM users u JOIN enrollments e ON e.user_id=u.id JOIN courses c ON c.id=e.course_id
    WHERE c.root_account_id=$1 AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($4::bigint IS NULL OR c.id=$4) AND e.last_activity_at IS NOT NULL AND ($1=$2 OR (
        EXISTS(SELECT FROM user_account_associations ua WHERE ua.account_id=$2 AND ua.user_id=u.id)
        AND EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
          AND ca.course_id=c.id AND ca.course_section_id IS NULL)))
    GROUP BY u.id ORDER BY u.id";

const ZERO: &str = "SELECT ARRAY[u.id::text,p.sis_user_id,u.sortable_name,s.id::text,s.sis_source_id,s.name,
        c.id::text,c.sis_source_id,c.name],ARRAY[]::timestamp[]
    FROM enrollments e JOIN courses c ON c.id=e.course_id AND c.workflow_state='available'
    JOIN course_sections s ON s.id=e.course_section_id AND s.workflow_state='active'
    JOIN users u ON u.id=e.user_id
    JOIN LATERAL (SELECT account_id,sis_user_id FROM pseudonyms WHERE user_id=u.id AND workflow_state='active'
        ORDER BY sis_user_id IS NULL,unique_id,position LIMIT 1) p ON p.account_id=e.root_account_id
    WHERE e.root_account_id=$1 AND e.type='StudentEnrollment' AND e.workflow_state='active' AND ($3::bigint IS NULL OR c.enrollment_term_id=$3)
      AND ($4::bigint IS NULL OR c.id=$4) AND (e.last_activity_at IS NULL OR e.last_activity_at<$5)
      AND NOT EXISTS(SELECT FROM enrollments other WHERE other.user_id=e.user_id AND other.course_id=e.course_id
        AND other.id<>e.id AND other.last_activity_at IS NOT NULL AND ($5::timestamp IS NULL OR other.last_activity_at>$5))
      AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
        AND ca.course_id=c.id AND ca.course_section_id IS NULL)) ORDER BY e.id";

const PORTFOLIOS: &str = "SELECT ARRAY[e.name,e.id::text,u.name,u.id::text,p.sis_user_id,p.unique_id,
        to_char(e.created_at,'YYYY-MM-DD HH24:MI:SS UTC'),to_char(e.updated_at,'YYYY-MM-DD HH24:MI:SS UTC'),
        e.public::text,e.workflow_state],ARRAY[]::timestamp[]
    FROM eportfolios e JOIN users u ON u.id=e.user_id JOIN pseudonyms p ON p.user_id=u.id
    WHERE p.account_id=$1 AND $2::bigint IS NOT NULL AND u.workflow_state<>'deleted'
      AND CASE WHEN $3 THEN e.workflow_state='deleted' ELSE e.workflow_state<>'deleted' END
      AND (NOT $4 OR NOT EXISTS(SELECT FROM enrollments en WHERE en.user_id=e.user_id))
    ORDER BY e.id";

const TOKENS: &str = "SELECT ARRAY[u.id::text,u.sortable_name,t.id::text,t.purpose,t.token_hint,
        CASE WHEN k.name='User-Generated' OR k.id::text=(SELECT value FROM settings WHERE name='User-Generated_developer_key_id')
        THEN concat(t.token_hint,'...') END,NULL,NULL,NULL,t.workflow_state,t.developer_key_id::text,k.name],
        ARRAY[t.created_at,t.permanent_expires_at,t.last_used_at]
    FROM access_tokens t JOIN users u ON u.id=t.user_id LEFT JOIN developer_keys k ON k.id=t.developer_key_id
    JOIN LATERAL (SELECT workflow_state FROM pseudonyms WHERE account_id=$1 AND user_id=u.id
        ORDER BY sis_user_id IS NULL,unique_id,position LIMIT 1) p ON ($3 OR p.workflow_state<>'deleted')
    WHERE (NOT $4 OR (t.workflow_state<>'deleted' AND (t.permanent_expires_at IS NULL OR t.permanent_expires_at>now())))
      AND ($1=$2 OR EXISTS(SELECT FROM user_account_associations ua WHERE ua.account_id=$2 AND ua.user_id=u.id))
    ORDER BY t.user_id,u.sortable_name,t.last_used_at DESC,t.id";

const TOOLS: &str = "WITH RECURSIVE tree AS (SELECT $2::bigint id UNION SELECT a.id FROM accounts a JOIN tree ON tree.id=a.parent_account_id)
    SELECT ARRAY[t.context_type,t.context_id::text,a.name,c.name,t.id::text,t.name,t.tool_id,
        to_char(t.created_at,'YYYY-MM-DD HH24:MI:SS UTC'),t.workflow_state,t.url,t.settings],ARRAY[]::timestamp[]
    FROM context_external_tools t
    LEFT JOIN courses c ON t.context_type='Course' AND c.id=t.context_id AND ($3 OR c.workflow_state<>'deleted')
    LEFT JOIN accounts a ON t.context_type='Account' AND a.id=t.context_id AND ($3 OR a.workflow_state<>'deleted')
    WHERE ($3 OR t.workflow_state NOT IN ('deleted','disabled')) AND (a.id IN (SELECT id FROM tree) OR
      (c.root_account_id=$1 AND EXISTS(SELECT FROM accounts ca WHERE ca.id=c.account_id AND ($3 OR ca.workflow_state<>'deleted'))
       AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
           AND ca.course_id=c.id AND ca.course_section_id IS NULL)))) ORDER BY t.id";

pub(super) async fn export(
    pool: &PgPool,
    account: i64,
    root: i64,
    kind: &str,
    params: &super::parameters::Parameters,
    format: impl Fn(Option<NaiveDateTime>) -> String,
) -> Result<(String, i64)> {
    let (header, query, date_start) = match kind {
        "last_user_access_csv" => ("user id,user sis id,user name,last access at,last ip", ACCESS, 3),
        "last_enrollment_activity_csv" => ("user id,user name,last activity at", ENROLLMENT, 2),
        "zero_activity_csv" => (
            "user id,user sis id,name,section id,section sis id,section name,course id,course sis id,course name",
            ZERO,
            0,
        ),
        "eportfolio_report_csv" => (
            "eportfolio_name,eportfolio_id,author_name,author_id,author_sis_id,author_login_id,created_at,updated_at,is_public,workflow_state",
            PORTFOLIOS,
            0,
        ),
        "user_access_tokens_csv" => (
            "user id,user name,id,purpose,token hint,visible token,creation,expiration,last used,status,dev key id,dev key name",
            TOKENS,
            6,
        ),
        "lti_report_csv" => (
            "context_type,context_id,account_name,course_name,tool_id,tool_type_name,tool_type_id,tool_created_at,privacy_level,launch_url,custom_fields",
            TOOLS,
            0,
        ),
        _ => return Err("unknown activity report".into()),
    };
    let mut csv = format!("{header}\n");
    type Record = (Vec<Option<String>>, Vec<Option<NaiveDateTime>>);
    let mut query = sqlx::query_as(query).bind(root).bind(account);
    query = match kind {
        "zero_activity_csv" => query.bind(params.term).bind(params.course).bind(params.start),
        "last_enrollment_activity_csv" => query.bind(params.term).bind(params.course),
        "last_user_access_csv" => query
            .bind(params.term)
            .bind(params.course)
            .bind(params.enabled("include_deleted")),
        "eportfolio_report_csv" => query
            .bind(params.enabled("include_deleted"))
            .bind(params.enabled("no_enrollments")),
        "user_access_tokens_csv" => query
            .bind(params.enabled("include_deleted"))
            .bind(params.enabled("exclude_deleted_and_expired")),
        "lti_report_csv" => query.bind(params.enabled("include_deleted")),
        _ => query,
    };
    let records: Vec<Record> = query.fetch_all(pool).await?;
    let count = records.len() as i64;
    for (mut fields, dates) in records {
        for (index, date) in dates.into_iter().enumerate() {
            fields[date_start + index] = Some(if date.is_none() && kind == "user_access_tokens_csv" {
                "never".into()
            } else {
                format(date)
            });
        }
        if kind == "lti_report_csv"
            && let Some(raw) = fields[10].take()
        {
            let config = canvas_core::yaml::decode(&raw)
                .and_then(|v| v.as_json())
                .map_err(|e| format!("tool settings: {e:?}"))?;
            if !config["custom_fields"].is_null() {
                fields[10] =
                    Some(canvas_web_core::api::Param::from_json(config["custom_fields"].clone()).ruby_inspect());
            }
        }
        row(
            &mut csv,
            &fields
                .iter()
                .map(|v| v.as_deref().unwrap_or_default())
                .collect::<Vec<_>>(),
        );
    }
    Ok((csv, count))
}

pub(super) async fn missing_submissions(
    pool: &PgPool,
    account: i64,
    root: i64,
    end: NaiveDateTime,
    params: &super::parameters::Parameters,
) -> Result<(String, i64, String, Vec<(String, canvas_core::yaml::RubyValue)>)> {
    let span = chrono::Duration::weeks(2);
    let end = params.end.or_else(|| params.start.map(|s| s + span)).unwrap_or(end);
    let start = params.start.unwrap_or(end - span).max(end - span);
    let states = params.states();
    let include = params.enabled("include_enrollment_state");
    let records: Vec<Vec<Option<String>>> = sqlx::query_scalar(
        "SELECT ARRAY[u.id::text,p.sis_user_id,u.sortable_name,
        s.id::text,s.sis_source_id,s.name,c.id::text,c.sis_source_id,c.name,e.workflow_state]
      FROM courses c JOIN enrollments e ON e.course_id=c.id AND e.root_account_id=c.root_account_id
        AND e.type='StudentEnrollment' JOIN course_sections s ON e.course_section_id=s.id
      JOIN users u ON u.id=e.user_id
      JOIN LATERAL (SELECT account_id,sis_user_id FROM pseudonyms WHERE user_id=u.id AND workflow_state<>'deleted'
        ORDER BY sis_user_id IS NULL,unique_id,position LIMIT 1) p ON p.account_id=c.root_account_id
      WHERE c.root_account_id=$1 AND c.workflow_state<>'deleted' AND ($5::bigint IS NULL OR c.enrollment_term_id=$5) AND ($6::bigint IS NULL OR c.id=$6) AND ($7::text[] IS NULL OR e.workflow_state=ANY($7))
        AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
         AND ca.course_id=c.id AND ca.course_section_id IS NULL))
        AND NOT EXISTS(SELECT FROM submissions sub JOIN assignments a ON sub.assignment_id=a.id
          WHERE sub.user_id=u.id AND a.context_type='Course' AND a.context_id=c.id AND sub.workflow_state<>'deleted'
            AND sub.submitted_at>$3 AND sub.submitted_at<$4)
      ORDER BY c.id,e.id",
    )
    .bind(root)
    .bind(account)
    .bind(start)
    .bind(end)
    .bind(params.term)
    .bind(params.course)
    .bind(&states)
    .fetch_all(pool)
    .await?;
    let mut csv = String::from(
        "user id,user sis id,user name,section id,section sis id,section name,course id,course sis id,course name\n",
    );
    if include {
        csv.pop();
        csv.push_str(",enrollment state\n");
    }
    for fields in &records {
        let fields = &fields[..if include { 10 } else { 9 }];
        row(
            &mut csv,
            &fields
                .iter()
                .map(|v| v.as_deref().unwrap_or_default())
                .collect::<Vec<_>>(),
        );
    }
    let iso = |date: NaiveDateTime| params.format_time(date);
    let mut parts = vec![
        params.term_label(),
        i18n::t(
            &params.locale,
            "account_reports.default.start_text",
            "Start At: %{start_at};",
            &[("start_at", &iso(start))],
        ),
        i18n::t(
            &params.locale,
            "account_reports.default.end_text",
            "End At: %{end_at};",
            &[("end_at", &iso(end))],
        ),
    ];
    let course_lbl = params.course_label();
    if !course_lbl.is_empty() {
        parts.push(course_lbl.trim().to_owned());
    }
    if include {
        parts.push(i18n::t(
            &params.locale,
            "account_reports.student.enrollment_state",
            "Include Enrollment State: true;",
            &[],
        ));
    }
    let states_str = states.map(|s| s.join(" ")).unwrap_or_else(|| "all".into());
    parts.push(i18n::t(
        &params.locale,
        "account_reports.student.enrollment_states",
        "Enrollment States: %{states};",
        &[("states", &states_str)],
    ));
    let extra_text = parts.join(" ");
    let extra_pairs = vec![
        ("start_at".into(), canvas_core::yaml::RubyValue::Str(iso(start))),
        ("end_at".into(), canvas_core::yaml::RubyValue::Str(iso(end))),
    ];
    Ok((csv, records.len() as i64, extra_text, extra_pairs))
}
