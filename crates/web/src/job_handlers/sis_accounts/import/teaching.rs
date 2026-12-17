//! Course, abstract course, section and cross-list rows.
use super::*;
use canvas_db::{enrollments_store as store, groups_collab_store::find_account_by_sis};
use canvas_web_core::{routes::calendar::tz::CalTz, time_parse};
use chrono::NaiveDateTime;

fn stuck(row: &Row<'_>, fields: Option<&str>, field: &str) -> bool {
    !row.enabled("override_sis_stickiness") && fields.unwrap_or_default().split(',').any(|f| f == field)
}

pub(super) async fn dates(env: &Env<'_>, row: &Row<'_>, label: &str) -> Result<[Option<NaiveDateTime>; 2], JobError> {
    let mut values = [None, None];
    for (i, key) in ["start_date", "end_date"].iter().enumerate() {
        if let Some(raw) = row.optional(key).filter(|s| *s != "<delete>") {
            match time_parse::chrono_zone_parse(&CalTz::utc(), raw, env.now()) {
                Ok(t) => values[i] = t,
                Err(_) => {
                    row.warning(env, format!("Bad date format for {label}")).await?;
                    break;
                }
            }
        }
    }
    Ok(values)
}

pub(super) async fn course(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let abstract_row = row.file.kind == "abstract_course";
    let field = if abstract_row {
        "abstract_course_id"
    } else {
        "course_id"
    };
    let key = row.get(field);
    let label = if abstract_row { "abstract course" } else { "course" };
    let status = row.get("status").to_lowercase();
    if key.is_empty() {
        return row
            .warning(
                env,
                if abstract_row {
                    "No abstract_course_id given for an abstract course"
                } else {
                    "No course_id given for a course"
                },
            )
            .await;
    }
    if abstract_row || row.optional("abstract_course_id").is_none() {
        for name in ["short_name", "long_name"] {
            if row.optional(name).is_none() {
                return row.warning(env, format!("No {name} given for {label} {key}")).await;
            }
        }
    }
    if !matches!(status.as_str(), "active" | "deleted")
        && (abstract_row || !matches!(status.as_str(), "published" | "unpublished" | "completed"))
    {
        return row
            .warning(
                env,
                format!("Improper status \"{}\" for {label} {key}", row.get("status")),
            )
            .await;
    }
    if status == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let mut account = None;
    for name in ["account_id", "fallback_account_id"] {
        if let Some(sis) = row.optional(name)
            && let Some(found) = find_account_by_sis(env.pool, row.root, sis).await?
        {
            account = Some(found.id);
            break;
        }
    }
    if !abstract_row
        && account.is_none()
        && let Some(sis) = row.optional("account_id")
    {
        return row
            .warning(env, format!("Account not found \"{sis}\" for course {key}"))
            .await;
    }
    let mut term = store::term_by_sis(env.pool, row.root, row.get("term_id"))
        .await?
        .filter(|t| abstract_row || t.workflow_state == "active")
        .map(|t| t.id);
    let now = env.now();
    let table = if abstract_row { "abstract_courses" } else { "courses" };
    let prev:Option<(i64,String,Option<String>,i64,i64)>=sqlx::query_as(&format!("SELECT id,workflow_state,stuck_sis_fields,account_id,enrollment_term_id FROM {table} WHERE root_account_id=$1 AND sis_source_id=$2"))
        .bind(row.root).bind(key).fetch_optional(env.pool).await?;
    let fields = prev.as_ref().and_then(|p| p.2.as_deref());
    let sticky = |field| stuck(row, fields, field);
    let previous = prev.as_ref().map(|p| p.1.as_str());
    let mut name = row.optional("long_name").map(str::to_owned);
    let mut code = row.optional("short_name").map(str::to_owned);
    let mut base = None;
    if !abstract_row && let Some(sis) = row.optional("abstract_course_id") {
        let template:Option<(i64,String,String,i64,i64)>=sqlx::query_as("SELECT id,name,short_name,account_id,enrollment_term_id FROM abstract_courses WHERE root_account_id=$1 AND sis_source_id=$2")
            .bind(row.root).bind(sis).fetch_optional(env.pool).await?;
        if let Some((id, long, short, a, t)) = template {
            base = Some(id);
            name.get_or_insert(long);
            code.get_or_insert(short);
            account.get_or_insert(a);
            term.get_or_insert(t);
        } else {
            row.warning(
                env,
                format!("unknown abstract course id {sis}, ignoring abstract course reference"),
            )
            .await?;
        }
    }
    if let Some((_, _, _, a, t)) = &prev {
        if sticky("account_id") || account.is_none() {
            account = Some(*a);
        }
        if sticky("enrollment_term_id") || (term.is_none() && !abstract_row) {
            term = Some(*t);
        }
        if sticky("name") {
            name = None;
        }
        if sticky(if abstract_row { "short_name" } else { "course_code" }) {
            code = None;
        }
    }
    let account = account.unwrap_or(row.root);
    let term = match term {
        Some(t) => t,
        None => store::ensure_default_term_id(env.pool, row.root, now).await?,
    };
    let state = match (abstract_row, status.as_str(), previous) {
        (true, _, _) => status.as_str(),
        (_, _, Some(old)) if sticky("workflow_state") => old,
        (_, "deleted" | "completed", _) => status.as_str(),
        (_, _, Some("completed" | "available")) | (_, "published", _) => "available",
        _ => "claimed",
    };
    let mut tx = env.pool.begin().await?;
    let id = if let Some((id, ..)) = prev.as_ref() {
        let short = if abstract_row { "short_name" } else { "course_code" };
        sqlx::query(&format!("UPDATE {table} SET account_id=$2,enrollment_term_id=$3,name=coalesce($4,name),{short}=coalesce($5,{short}),
            sis_batch_id=$6,workflow_state=$7,updated_at=$8,stuck_sis_fields=CASE WHEN $9 THEN NULL ELSE stuck_sis_fields END WHERE id=$1"))
            .bind(id).bind(account).bind(term).bind(name).bind(code).bind(row.batch).bind(state).bind(now).bind(row.enabled("clear_sis_stickiness")).execute(&mut *tx).await?;
        *id
    } else if abstract_row {
        sqlx::query_scalar("INSERT INTO abstract_courses(root_account_id,account_id,enrollment_term_id,name,short_name,sis_source_id,sis_batch_id,workflow_state,created_at,updated_at)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9) RETURNING id")
            .bind(row.root).bind(account).bind(term).bind(name).bind(code).bind(key).bind(row.batch).bind(state).bind(now).fetch_one(&mut *tx).await?
    } else {
        sqlx::query_scalar("INSERT INTO courses(root_account_id,account_id,enrollment_term_id,name,course_code,sis_source_id,sis_batch_id,workflow_state,created_at,updated_at,uuid,allow_student_wiki_edits,default_view)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9,$10,false,'modules') RETURNING id")
            .bind(row.root).bind(account).bind(term).bind(name).bind(code).bind(key).bind(row.batch).bind(state).bind(now).bind(file_store::generate_uuid()).fetch_one(&mut *tx).await?
    };
    if !abstract_row {
        let [start, end] = dates(env, row, &format!("course {key}")).await?;
        let present =
            |k: &str| !sticky("start_at") && !sticky("conclude_at") && row.file.headers.iter().any(|h| h == k);
        sqlx::query("UPDATE courses SET integration_id=coalesce($2,integration_id),abstract_course_id=coalesce($3,abstract_course_id),
            start_at=CASE WHEN $4 THEN $5 ELSE start_at END,conclude_at=CASE WHEN $6 THEN $7 ELSE conclude_at END,
            restrict_enrollments_to_course_dates=CASE WHEN $8 THEN $9 ELSE restrict_enrollments_to_course_dates END WHERE id=$1")
            .bind(id).bind(row.optional("integration_id")).bind(base).bind(present("start_date")).bind(start).bind(present("end_date")).bind(end)
            .bind((present("start_date")||present("end_date")) && !sticky("restrict_enrollments_to_course_dates")).bind(start.is_some()||end.is_some()).execute(&mut *tx).await?;
    }
    row.change(
        &mut tx,
        if abstract_row { "AbstractCourse" } else { "Course" },
        id,
        previous,
        state,
        now,
    )
    .await?;
    tx.commit().await?;
    if !abstract_row {
        canvas_jobs::registry::update_course_associations(env, &[id], false).await?;
    }
    Ok(true)
}

async fn move_section(
    tx: &mut sqlx::PgConnection,
    section: &store::SectionRow,
    target: i64,
    original: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let root = section.root_account_id;
    store::touch_section_enrollments_and_users(tx, section.id, now).await?;
    store::move_section_to_course(tx, section.id, target, root, original, now).await?;
    store::delete_section_overrides_and_visibilities(tx, section.id, now).await?;
    let mut users: Vec<_> = store::section_enrollments_for_recalc(tx, section.id)
        .await?
        .into_iter()
        .map(|e| e.user_id)
        .collect();
    users.sort_unstable();
    users.dedup();
    if !users.is_empty() {
        store::move_section_enrollments(tx, section.id, target, root).await?;
        store::carry_over_and_auto_add_favorites(tx, &users, section.course_id, target, root, now).await?;
        canvas_db::courses_rows::invalidate_course_enrollment_states(tx, target).await?;
    }
    Ok(())
}

pub(super) async fn section(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let course = row.get("course_id");
    let key = row.get("section_id");
    let name = row.optional("name");
    let state = row.get("status").to_lowercase();
    if key.is_empty() {
        return row
            .warning(env, format!("No section_id given for a section in course {course}"))
            .await;
    }
    if course.is_empty() {
        return row
            .warning(env, format!("No course_id given for a section {key}"))
            .await;
    }
    let old = store::section_by_sis(env.pool, row.root, key).await?;
    if name.is_none() && (state == "active" || old.is_none()) {
        return row
            .warning(env, format!("No name given for section {key} in course {course}"))
            .await;
    }
    if !matches!(state.as_str(), "active" | "deleted") {
        return row
            .warning(
                env,
                format!(
                    "Improper status \"{}\" for section {key} in course {course}",
                    row.get("status")
                ),
            )
            .await;
    }
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let Some(target) = store::course_by_sis(env.pool, row.root, course).await? else {
        return row
            .warning(
                env,
                format!("Section {key} references course {course} which doesn't exist"),
            )
            .await;
    };
    let [mut start, mut end] = dates(env, row, &format!("section {key}")).await?;
    let now = env.now();
    let mut courses = vec![target.id];
    let mut tx = env.pool.begin().await?;
    let is_new = old.is_none();
    let mut invalidate = false;
    let id = if let Some(section) = old {
        let sticky = |k| stuck(row, section.stuck_sis_fields.as_deref(), k);
        if section.course_id != target.id && section.nonxlist_course_id != Some(target.id) && !sticky("course_id") {
            move_section(&mut tx, &section, target.id, None, now).await?;
            courses.push(section.course_id);
            courses.extend(section.nonxlist_course_id);
        }
        if sticky("start_at") || sticky("end_at") {
            start = section.start_at;
            end = section.end_at;
        }
        let restrict = if sticky("restrict_enrollments_to_section_dates") {
            section.restrict_enrollments_to_section_dates
        } else {
            Some(start.is_some() || end.is_some())
        };
        invalidate = section.restrict_enrollments_to_section_dates != restrict
            || (restrict == Some(true) && (start != section.start_at || end != section.end_at));
        sqlx::query("UPDATE course_sections SET name=coalesce($2,name),integration_id=coalesce($3,integration_id),start_at=$4,end_at=$5,
            restrict_enrollments_to_section_dates=coalesce($6,restrict_enrollments_to_section_dates),
            default_section=CASE WHEN workflow_state='deleted' AND $7='active' AND EXISTS(SELECT FROM course_sections s
              WHERE s.course_id=course_sections.course_id AND s.default_section AND s.workflow_state='active') THEN false ELSE default_section END WHERE id=$1")
            .bind(section.id).bind(name.filter(|_|!sticky("name"))).bind(row.optional("integration_id")).bind(start).bind(end)
            .bind((!sticky("restrict_enrollments_to_section_dates")).then_some(start.is_some()||end.is_some())).bind(&state).execute(&mut *tx).await?;
        section.id
    } else {
        let default = store::default_section(env.pool, target.id).await?.is_none();
        store::insert_section(
            &mut tx,
            &store::NewSection {
                course_id: target.id,
                root_account_id: row.root,
                name: name.unwrap_or_default(),
                sis_source_id: Some(key),
                integration_id: row.optional("integration_id"),
                start_at: start,
                end_at: end,
                restrict_enrollments_to_section_dates: Some(start.is_some() || end.is_some()),
                default_section: Some(default),
            },
            now,
        )
        .await?
        .id
    };
    sqlx::query(
        "UPDATE course_sections SET sis_batch_id=$2,workflow_state=$3,updated_at=$4,
        stuck_sis_fields=CASE WHEN $5 THEN NULL ELSE stuck_sis_fields END WHERE id=$1",
    )
    .bind(id)
    .bind(row.batch)
    .bind(&state)
    .bind(now)
    .bind(row.enabled("clear_sis_stickiness") || (!row.enabled("add_sis_stickiness") && is_new))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    canvas_jobs::registry::update_course_associations(env, &courses, false).await?;
    if invalidate {
        use super::super::{RubyOptions, Strand, ruby};
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("EnrollmentState", "invalidate_states_for_course_or_section").arg(
                R::ActiveRecord {
                    class: "CourseSection".into(),
                    id,
                },
            ),
        );
        let shard = ruby::shard_id_from_default(canvas_db::default_shard_id(env.pool).await?);
        if env.local {
            Call::parse(0, shard, &job.tag(), &job.handler())?.perform(env).await?;
        } else {
            let opts = RubyOptions {
                strand: Strand::N("invalidate_enrollment_states".into(), Some(row.root.to_string())),
                shard_id: shard,
                ..Default::default()
            };
            let mut tx = canvas_db::shards::job_transaction(env.pool).await?;
            ruby::enqueue(&mut tx, &job, &opts, now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            tx.commit().await?;
        }
    }
    if state == "deleted" {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM enrollments WHERE course_section_id=$1 AND workflow_state='active' ORDER BY id",
        )
        .bind(id)
        .fetch_all(env.pool)
        .await?;
        if !ids.is_empty() {
            let mut tx = env.pool.begin().await?;
            // SectionImporter flushes its rollback records only alongside deleted enrollments.
            row.change(&mut tx, "CourseSection", id, Some("active"), "deleted", now)
                .await?;
            for &enrollment in &ids {
                row.change(&mut tx, "Enrollment", enrollment, Some("active"), "deleted", now)
                    .await?;
            }
            tx.commit().await?;
            crate::job_handlers::courses::sections::destroy_batch(
                env,
                canvas_db::default_shard_id(env.pool).await?,
                &ids,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE discussion_topic_section_visibilities SET workflow_state='deleted' WHERE course_section_id=$1",
        )
        .bind(id)
        .execute(env.pool)
        .await?;
    }
    Ok(true)
}

pub(super) async fn xlist(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let course = row.get("xlist_course_id");
    let key = row.get("section_id");
    let state = row.get("status").to_lowercase();
    if course.is_empty() {
        return row.warning(env, "No xlist_course_id given for a cross-listing").await;
    }
    if key.is_empty() {
        return row.warning(env, "No section_id given for a cross-listing").await;
    }
    if !matches!(state.as_str(), "active" | "deleted") {
        return row
            .warning(
                env,
                format!("Improper status \"{}\" for a cross-listing", row.get("status")),
            )
            .await;
    }
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let Some(section) = store::section_by_sis(env.pool, row.root, key).await? else {
        return row
            .warning(env, format!("A cross-listing referenced a non-existent section {key}"))
            .await;
    };
    if stuck(row, section.stuck_sis_fields.as_deref(), "course_id") {
        return Ok(false);
    }
    let now = env.now();
    let current = section.course_id;
    let found = store::course_by_sis(env.pool, row.root, course).await?;
    let mut tx = env.pool.begin().await?;
    let (target, original) = if state == "deleted" {
        if found.is_some_and(|c| c.id != current) {
            return Ok(true);
        }
        (section.nonxlist_course_id.unwrap_or(current), None)
    } else {
        let target = if let Some(course) = found {
            if course.workflow_state == "deleted" {
                store::restore_deleted_course_claimed(&mut tx, course.id, now).await?;
            }
            course.id
        } else {
            sqlx::query_scalar("INSERT INTO courses(root_account_id,account_id,enrollment_term_id,name,course_code,sis_source_id,sis_batch_id,
                workflow_state,created_at,updated_at,uuid,allow_student_wiki_edits,default_view,start_at,conclude_at,restrict_enrollments_to_course_dates,template_course_id)
                SELECT root_account_id,account_id,enrollment_term_id,name,course_code,$2,$3,'claimed',$4,$4,$5,false,'modules',start_at,conclude_at,
                restrict_enrollments_to_course_dates,id FROM courses WHERE id=$1 RETURNING id")
                .bind(current).bind(course).bind(row.batch).bind(now).bind(file_store::generate_uuid()).fetch_one(&mut *tx).await?
        };
        (target, section.nonxlist_course_id.or(Some(current)))
    };
    if current != target {
        move_section(&mut tx, &section, target, original, now).await?;
    }
    tx.commit().await?;
    let mut courses = vec![current, target];
    courses.extend(section.nonxlist_course_id);
    courses.sort_unstable();
    courses.dedup();
    canvas_jobs::registry::update_course_associations(env, &courses, false).await?;
    Ok(true)
}
