//! Outcomes::CSVImporter processes rows in order. A bad row is recorded and
//! does not stop its siblings. A malformed file fails the whole import.
use super::{
    Call, Clock, Env, JobError, R, csv,
    outcome_parse::{self, Record},
};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{outcomes_rubrics_rows as db, outcomes_rubrics_writes as writes};
use canvas_web_core::routes::{
    lti::asset_processor::resubmit::Notifier,
    outcomes_rubrics::common::{ContextObj, OutcomeCriterion, OutcomeRating},
};
use canvas_web_grading::routes::outcomes_rubrics::{CALCULATION_METHODS, default_calculation_int};
use sqlx::PgConnection;

struct Import<'a> {
    env: &'a Env<'a>,
    id: i64,
    context: ContextObj,
    root: i64,
    parent: Option<i64>,
    default_method: &'static str,
}

fn criterion(row: &Record<'_>, previous: Option<&str>) -> Result<String, JobError> {
    let title = row.value("title");
    if row.ratings.is_empty() && row.mastery.is_none() {
        if let Some(raw) = previous {
            return Ok(raw.into());
        }
        // The built-in scale has integer values. Explicit CSV points are floats.
        fn integral(v: &mut Y) {
            match v {
                Y::Float(f) => *v = Y::Int(*f as i64),
                Y::Array(items) => items.iter_mut().for_each(integral),
                Y::Hash(fields) => fields.iter_mut().for_each(|(_, v)| integral(v)),
                _ => {}
            }
        }
        let mut scale = OutcomeCriterion::default_criterion();
        scale.description = title.into();
        let mut value = scale.to_yaml_value();
        integral(&mut value);
        return Ok(yaml::encode(&Y::Hash(vec![(
            Y::Symbol("rubric_criterion".into()),
            value,
        )])));
    }
    let scale = OutcomeCriterion {
        description: title.into(),
        ratings: row
            .ratings
            .iter()
            .map(|&(points, description)| OutcomeRating {
                points,
                description: description.into(),
                mastery: None,
                color: None,
            })
            .collect(),
        mastery_points: row.mastery,
        points_possible: row.ratings.first().map(|p| p.0),
    };
    scale
        .encode_into_data(previous)
        .map_err(|e| JobError::new(e.0))
}

impl Import<'_> {
    async fn apply(
        &self,
        conn: &mut PgConnection,
        row: Record<'_>,
    ) -> Result<Option<String>, JobError> {
        let (mut kind, mut context) = self
            .context
            .context_pair()
            .ok_or_else(|| JobError::new("Invalid import context"))?;
        let now = self.env.now();
        let guid = row.value("vendor_guid");
        let title = row.value("title");
        let mut name = self.context.name().to_owned();
        let mut account = self.context.course().map_or(context, |c| c.account_id);
        let is_group = row.value("object_type") == "group";
        let deleted = row.value("workflow_state") == "deleted";
        if let Some(course) = row.get("course_id") {
            if kind != "Account" {
                return Ok(Some("Cannot import to other courses".into()));
            }
            let Some(c) = db::find_course(self.env.pool, course.parse().unwrap_or(0)).await? else {
                return Ok(Some(format!("Course with canvas id {course} not found")));
            };
            if !db::account_chain_ids(self.env.pool, c.account_id)
                .await?
                .contains(&context)
            {
                return Ok(Some(format!(
                    "Target course {course} is not a child of current account ({name})"
                )));
            }
            kind = "Course";
            context = c.id;
            account = c.account_id;
            name = c.name.unwrap_or_default();
        }
        let indirect = !is_group && row.fields.contains_key("course_id");
        let mut parents: Vec<(i64, String, i64)> = Vec::new();
        if let Some(parent_guids) = row.get("parent_guids") {
            let mut missing = Vec::new();
            for key in parent_guids.split_whitespace() {
                let group:Option<(i64,String,i64)>=sqlx::query_as("SELECT id,context_type,context_id FROM learning_outcome_groups WHERE outcome_import_id=$1 AND vendor_guid=$2 AND ($3 OR (context_type=$4 AND context_id=$5)) ORDER BY id LIMIT 1")
 .bind(self.id).bind(key).bind(indirect).bind(kind).bind(context).fetch_optional(&mut *conn).await?;
                if let Some(g) = group {
                    if !parents.contains(&g) {
                        parents.push(g)
                    }
                } else if !missing.contains(&key) {
                    missing.push(key)
                }
            }
            if !missing.is_empty() {
                return Ok(Some(format!(
                    "Parent references not found prior to this row: {missing:?}"
                )));
            }
        } else {
            let group = if let Some(id) = self.parent {
                id
            } else {
                let id:Option<i64>=sqlx::query_scalar("SELECT id FROM learning_outcome_groups WHERE context_type=$1 AND context_id=$2 AND learning_outcome_group_id IS NULL AND workflow_state='active' ORDER BY id LIMIT 1").bind(kind).bind(context).fetch_optional(&mut *conn).await?;
                match id {
                    Some(id) => id,
                    None => {
                        writes::create_outcome_group(
                            &mut *conn,
                            Some((kind, context)),
                            None,
                            &name,
                            None,
                            None,
                            self.root,
                            now,
                        )
                        .await?
                        .id
                    }
                }
            };
            parents.push((group, kind.to_owned(), context))
        }
        if is_group {
            if parents.len() != 1 {
                return Ok(Some("An outcome group can only have one parent".into()));
            }
            let canvas_id = guid
                .strip_prefix("canvas_outcome_group:")
                .and_then(|s| s.parse::<i64>().ok());
            let prior:Option<(i64,Option<i64>)>=sqlx::query_as("SELECT id,outcome_import_id FROM learning_outcome_groups WHERE context_type=$1 AND context_id=$2 AND (vendor_guid=$3 OR id=$4) ORDER BY workflow_state='active' DESC,id LIMIT 1").bind(kind).bind(context).bind(guid).bind(canvas_id).fetch_optional(&mut *conn).await?;
            let parent = parents[0].0;
            let desc = row.value("description");
            let gid = match prior {
                Some((_, Some(import))) if import == self.id => {
                    return Ok(Some(format!(
                        "Group \"{guid}\" has already appeared in this import"
                    )));
                }
                Some((id, _)) => {
                    let cycle:bool=sqlx::query_scalar("WITH RECURSIVE chain AS (SELECT id,learning_outcome_group_id FROM learning_outcome_groups WHERE id=$1 UNION SELECT g.id,g.learning_outcome_group_id FROM learning_outcome_groups g JOIN chain c ON g.id=c.learning_outcome_group_id) SELECT EXISTS(SELECT 1 FROM chain WHERE id=$2)").bind(parent).bind(id).fetch_one(&mut *conn).await?;
                    if cycle {
                        return Ok(Some(format!(
                            "Cyclic reference detected when importing: {guid}"
                        )));
                    }
                    sqlx::query("UPDATE learning_outcome_groups SET learning_outcome_group_id=$2,title=$3,description=$4,vendor_guid=$5,updated_at=$6 WHERE id=$1").bind(id).bind(parent).bind(title).bind(desc).bind(guid).bind(now).execute(&mut *conn).await?;
                    id
                }
                None if canvas_id.is_some() => {
                    return Ok(Some(format!(
                        "Outcome group with canvas id {} not found",
                        row.value("canvas_id")
                    )));
                }
                None => {
                    writes::create_outcome_group(
                        &mut *conn,
                        Some((kind, context)),
                        Some(parent),
                        title,
                        Some(desc),
                        Some(guid),
                        self.root,
                        now,
                    )
                    .await?
                    .id
                }
            };
            sqlx::query("UPDATE learning_outcome_groups SET workflow_state=$2,outcome_import_id=$3 WHERE id=$1").bind(gid).bind(if deleted{"deleted"}else{"active"}).bind(self.id).execute(&mut *conn).await?;
            writes::touch_outcome_group_chain_on(&mut *conn, parent, now).await?;
            return Ok(None);
        }
        let canvas_id = guid
            .strip_prefix("canvas_outcome:")
            .and_then(|s| s.parse::<i64>().ok());
        let existing:Option<(i64,Option<i64>,Option<String>,Option<i64>,Option<String>,String,Option<String>,Option<String>)>=sqlx::query_as(
 "SELECT id,outcome_import_id,context_type,context_id,data,short_description,description,display_name FROM learning_outcomes
 WHERE ($1::bigint IS NULL AND vendor_guid=$2) OR id=$1 ORDER BY workflow_state='active' DESC,id LIMIT 1")
 .bind(canvas_id).bind(guid).fetch_optional(&mut *conn).await?;
        if canvas_id.is_some() && existing.is_none() {
            return Ok(Some(format!(
                "Outcome with canvas id \"{}\" not found",
                row.value("canvas_id")
            )));
        }
        let method = row.get("calculation_method").unwrap_or(self.default_method);
        if !CALCULATION_METHODS.contains(&method) {
            return Ok(Some(
                "Calculation method is not included in the list".into(),
            ));
        }
        let calc = row
            .get("calculation_int")
            .and_then(|s| s.parse::<i16>().ok())
            .or_else(|| default_calculation_int(method));
        let code = format!("{}_{}", kind.to_lowercase(), context);
        let desc = row.get("description");
        let display = row.get("display_name");
        let data = criterion(&row, existing.as_ref().and_then(|e| e.4.as_deref()))?;
        let mut local = true;
        let oid = if let Some((id, import, ct, cid, _, old_title, old_desc, old_display)) = existing
        {
            if import == Some(self.id) {
                return Ok(Some(format!(
                    "Outcome \"{guid}\" has already appeared in this import"
                )));
            }
            local = ct.as_deref() == Some(kind) && cid == Some(context);
            if !local {
                let origin = match (ct.as_deref(), cid) {
                    (Some("Account"), Some(id)) => db::find_account(self.env.pool, id)
                        .await?
                        .and_then(|a| a.name)
                        .unwrap_or_default(),
                    (Some("Course"), Some(id)) => db::find_course(self.env.pool, id)
                        .await?
                        .and_then(|c| c.name)
                        .unwrap_or_default(),
                    _ => "the global context".into(),
                };
                if ct.is_some()
                    && !(ct.as_deref() == Some("Account")
                        && db::account_chain_ids(self.env.pool, account)
                            .await?
                            .contains(&cid.unwrap_or_default()))
                {
                    return Ok(Some(format!(
                        "Outcome with ID {guid} already exists in another unrelated course or account ({origin})"
                    )));
                }
                if old_title != title
                    || old_desc.as_deref() != desc
                    || old_display.as_deref() != display
                {
                    return Ok(Some(format!(
                        "Cannot modify outcome from another context: outcome must be modified in \"{origin}\""
                    )));
                }
            } else {
                writes::update_outcome(
                    &mut *conn,
                    &writes::UpdateOutcome {
                        id,
                        short_description: title,
                        display_name: display,
                        description: desc,
                        vendor_guid: Some(guid),
                        data: Some(&data),
                        calculation_method: method,
                        calculation_int: calc,
                        now,
                    },
                )
                .await?;
            }
            id
        } else {
            writes::create_outcome(
                &mut *conn,
                &writes::NewOutcome {
                    context_type: Some(kind),
                    context_id: Some(context),
                    context_code: Some(&code),
                    short_description: title,
                    display_name: display,
                    description: desc,
                    vendor_guid: Some(guid),
                    data: Some(&data),
                    calculation_method: method,
                    calculation_int: calc,
                    root_account_ids: &[self.root],
                    now,
                },
            )
            .await?
            .id
        };
        if deleted {
            parents.clear()
        }
        for (gid, ct, cid) in &parents {
            let res=sqlx::query("UPDATE content_tags SET workflow_state='active' WHERE tag_type='learning_outcome_association' AND content_id=$1 AND associated_asset_id=$2 AND associated_asset_type='LearningOutcomeGroup'").bind(oid).bind(gid).execute(&mut *conn).await?;
            if res.rows_affected() == 0 {
                writes::create_outcome_link(
                    &mut *conn,
                    *gid,
                    oid,
                    title,
                    ct,
                    *cid,
                    &format!("{}_{}", ct.to_lowercase(), cid),
                    self.root,
                    now,
                )
                .await?;
            }
        }
        let keep: Vec<_> = parents.iter().map(|p| p.0).collect();
        sqlx::query("UPDATE content_tags SET workflow_state='deleted',updated_at=$5 WHERE tag_type='learning_outcome_association' AND content_id=$1 AND associated_asset_type='LearningOutcomeGroup' AND context_type=$2 AND context_id=$3 AND NOT associated_asset_id=ANY($4) AND workflow_state='active'").bind(oid).bind(kind).bind(context).bind(&keep).bind(now).execute(&mut *conn).await?;
        if local {
            sqlx::query("UPDATE learning_outcomes SET outcome_import_id=$2,workflow_state=CASE WHEN $3 AND NOT EXISTS(SELECT 1 FROM content_tags WHERE tag_type='learning_outcome_association' AND content_id=$1 AND workflow_state='active') THEN 'deleted' ELSE 'active' END WHERE id=$1").bind(oid).bind(self.id).bind(deleted).execute(&mut *conn).await?;
            let friendly = row.get("friendly_description");
            let res=sqlx::query("UPDATE outcome_friendly_descriptions SET description=COALESCE($4,description),workflow_state=CASE WHEN $4 IS NULL THEN 'deleted' ELSE 'active' END,updated_at=$5 WHERE learning_outcome_id=$1 AND context_type=$2 AND context_id=$3").bind(oid).bind(kind).bind(context).bind(friendly).bind(now).execute(&mut *conn).await?;
            if let Some(value) = friendly
                && res.rows_affected() == 0
            {
                sqlx::query("INSERT INTO outcome_friendly_descriptions(learning_outcome_id,context_type,context_id,root_account_id,description,workflow_state,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,'active',$6,$6)").bind(oid).bind(kind).bind(context).bind(self.root).bind(value).bind(now).execute(&mut *conn).await?;
            }
        }
        Ok(None)
    }
}
async fn notify(
    import: &Import<'_>,
    user: i64,
    failed: bool,
    errors: &[(i32, String)],
) -> Result<(), JobError> {
    use canvas_jobs::ruby::{self, RubyJob, RubyOptions};
    use canvas_web_core::routes::auth::otp_mail;
    use chrono::Datelike;
    let env = import.env;
    let pool = env.pool;
    let (_, name) = canvas_db::submissions_rows::find_active_user_name(pool, user)
        .await?
        .ok_or_else(|| JobError::not_found("User"))?;
    let name = name.split('@').next().unwrap_or_default();
    let root = canvas_db::accounts::find(pool, import.root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = canvas_web_core::Ctx::for_service(
        super::super::app(),
        Clock::Frozen(env.now().and_utc()),
        root,
    );
    let host = canvas_web_core::notifications::base_url(&ctx);
    let url = format!("{host}/{}/outcomes", import.context.api_segment());
    let issues = errors
        .iter()
        .take(if failed { 1 } else { 100 })
        .map(|(n, message)| format!("Row {n}: {message}"))
        .collect::<Vec<_>>()
        .join("\n");
    let subject = if failed {
        "Outcomes Import Failed"
    } else {
        "Outcomes Import Completed"
    };
    let summary = if failed {
        format!(
            "Your outcomes import failed due to an error with your import. Please examine your file and attempt the upload again at {url}\n\nThe following error occurred:\n{issues}\n\nTo view the proper import format, please review the Canvas API Docs at {host}/doc/api/file.outcomes_csv.html"
        )
    } else if errors.is_empty() {
        format!("Your outcomes were successfully imported. You can now manage them at {url}")
    } else {
        format!(
            "Your outcomes were successfully imported, but with the following issues (up to the first 100 warnings):\n\n{issues}\n\nYou can now manage them at {url}"
        )
    };
    let body = format!("Hello {name},\n\n{summary}\n\nThank you,\nInstructure");
    let address = canvas_db::notify_store::user_primary_email(pool, user).await?;
    let now = env.now();
    let iso = now.date().iso_week();
    let dispatch = now + chrono::TimeDelta::minutes(5);
    let mut tx = pool.begin().await?;
    let message_id:i64=sqlx::query_scalar(&format!("INSERT INTO public.messages_{}_{:02}
 (id, \"to\", \"from\", subject, body, delay_for, dispatch_at, workflow_state, communication_channel_id, user_id, created_at, updated_at, path_type, from_name, to_email)
 VALUES(nextval('public.messages_id_seq'), $1, 'notifications@instructure.com',$2,$3,0,$4,'staged',
 (SELECT id FROM communication_channels WHERE user_id=$5 AND path_type='email' AND path=$1 AND workflow_state<>'deleted' ORDER BY position,id LIMIT 1),$5,$6,$6,'email','Instructure Canvas',true) RETURNING id",iso.year(),iso.week()))
 .bind(&address).bind(subject).bind(&body).bind(dispatch).bind(user).bind(now).fetch_one(&mut *tx).await?;
    let opts = RubyOptions {
        priority: 25,
        max_attempts: 15,
        run_at: Some(dispatch),
        shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        ..Default::default()
    };
    ruby::enqueue(
        &mut tx,
        &RubyJob::MessageDeliverWorker { message_id },
        &opts,
        now,
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    tx.commit().await?;
    otp_mail::deliver(
        &ctx,
        otp_mail::Mail {
            to: address.unwrap_or_default(),
            subject: subject.into(),
            text: body,
            html: None,
            auto_generated: false,
        },
    )
    .await
    .map_err(|e| JobError::new(e.0))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Expected outcome import"));
    };
    let id = *id;
    let pool = env.pool;
    let now = env.now();
    let (kind,cid,file,parent,user):(String,i64,i64,Option<i64>,Option<i64>)=sqlx::query_as(
 "SELECT context_type,context_id,attachment_id,learning_outcome_group_id,user_id FROM outcome_imports WHERE id=$1")
 .bind(id).fetch_optional(pool).await?.ok_or_else(||JobError::not_found(class))?;
    let (context, table) = match kind.as_str() {
        "Course" => (
            ContextObj::Course(
                db::find_course(pool, cid)
                    .await?
                    .ok_or_else(|| JobError::not_found("Course"))?,
            ),
            "courses",
        ),
        "Account" => (
            ContextObj::Account(
                db::find_account(pool, cid)
                    .await?
                    .ok_or_else(|| JobError::not_found("Account"))?,
            ),
            "accounts",
        ),
        _ => return Err(JobError::new("Invalid outcome import context")),
    };
    let root = context.root_account_id(cid);
    let flags = Notifier::new(super::super::app(), Some(root), now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let standard = flags
        .flag(root, "outcomes_new_decaying_average_calculation")
        .await
        .map_err(|e| JobError::new(e.0))?;
    let import = Import {
        env,
        id,
        context,
        root,
        parent,
        default_method: if standard {
            "standard_decaying_average"
        } else {
            "decaying_average"
        },
    };
    sqlx::query(&format!(
        "UPDATE {table} SET latest_outcome_import_id=$2,updated_at=$3 WHERE id=$1"
    ))
    .bind(cid)
    .bind(id)
    .bind(now)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE outcome_imports SET workflow_state='importing',progress=0,updated_at=$2 WHERE id=$1").bind(id).bind(now).execute(pool).await?;
    let input = csv::outcomes(env, file).await;
    let mut errors = Vec::new();
    let mut failure = None;
    match input {
        Err(_) => failure = Some("Invalid CSV File".into()),
        Ok(rows) if rows.is_empty() => failure = Some("File has no data".into()),
        Ok(rows) => match outcome_parse::headers(&rows[0]) {
            Err(reason) => failure = Some(reason),
            Ok(_) if rows.len() == 1 => failure = Some("File has no outcomes data".into()),
            Ok(headers) => {
                for (chunk, rows) in rows.chunks(1000).enumerate() {
                    let mut tx = pool.begin().await?;
                    let mut warnings = Vec::new();
                    for (offset, row) in rows.iter().enumerate() {
                        let line = (1000 * chunk + offset + 1) as i32;
                        if line == 1
                            || row
                                .iter()
                                .all(|v| v.as_deref().is_none_or(|v| v.trim().is_empty()))
                        {
                            continue;
                        }
                        // In Ruby row[headers.length..] is nil when a short record ends
                        // before the ratings column. The importer rolls back this batch.
                        if row.len() < headers.len() {
                            let msg = "undefined method 'last' for nil";
                            let report =
                                super::capture::capture(env, "outcomes_import", msg, vec![])
                                    .await?;
                            failure = Some(format!(
                                "An unexpected error has occurred: see error report {report}"
                            ));
                            break;
                        }
                        let warning = match Record::parse(&headers, row) {
                            Err(e) => Some(e),
                            Ok(row) => import.apply(&mut tx, row).await?,
                        };
                        if let Some(message) = warning {
                            warnings.push((line, message))
                        }
                    }
                    if failure.is_some() {
                        tx.rollback().await?;
                        break;
                    }
                    tx.commit().await?;
                    errors.extend(warnings);
                }
            }
        },
    }
    let failed = failure.is_some();
    if let Some(reason) = failure {
        errors.push((1, reason))
    }
    let mut tx = pool.begin().await?;
    for (index, (line, message)) in errors.iter().enumerate() {
        sqlx::query("INSERT INTO outcome_import_errors(outcome_import_id,\"row\",message,failure,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$5)").bind(id).bind(line).bind(message).bind(failed&&index+1==errors.len()).bind(now).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE outcome_imports SET workflow_state=$2,progress=CASE WHEN $2='succeeded' THEN 100 ELSE progress END,updated_at=$3 WHERE id=$1").bind(id).bind(if failed{"failed"}else{"succeeded"}).bind(now).execute(&mut *tx).await?;
    tx.commit().await?;
    if let Some(uid) = user {
        notify(&import, uid, failed, &errors).await?
    }
    Ok(())
}
