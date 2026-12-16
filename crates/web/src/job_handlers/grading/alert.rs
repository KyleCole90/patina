//! AssignmentUtil::StudentAwarenessAnalyzer and Upcoming Assignment Alert.
use super::{Call, Env, JobError, R};
use canvas_db::{assignment_slm, assignments_store as store, notify_store::Rendered};
use canvas_web_core::{notifications as mail, redirect::html_escape};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::Str(kind), R::Int(id)] = call.args.as_slice() else {
        return Err(JobError::new("Invalid due date reminder"));
    };
    let pool = env.pool;
    let now = env.now();
    let ov = match kind.as_str() {
        "Assignment" => None,
        "AssignmentOverride" => {
            let Some(ov) = store::find_override_by_id(pool, *id)
                .await?
                .filter(|r| r.workflow_state == "active")
            else {
                return Ok(());
            };
            Some(ov)
        }
        _ => return Ok(()),
    };
    let assignment = match &ov {
        None => *id,
        Some(row) => match row.assignment_id {
            Some(a) => a,
            None => return Ok(()),
        },
    };
    let Some((course,root,title,name))=sqlx::query_as::<_,(i64,i64,String,String)>(
        "SELECT c.id,c.root_account_id,COALESCE(a.title,''),COALESCE(c.name,'') FROM public.assignments a
            JOIN public.courses c ON c.id=a.context_id AND a.context_type='Course'
            WHERE a.id=$1 AND a.due_at IS NOT NULL AND a.workflow_state<>'deleted'")
        .bind(assignment).fetch_optional(pool).await? else{return Ok(())};
    let users = if let Some(ov) = ov {
        Some(match (ov.set_type.as_deref(), ov.set_id) {
            (Some("ADHOC"), _) => assignment_slm::override_student_ids(pool, ov.id).await?,
            (Some("CourseSection"), Some(section)) => {
                assignment_slm::participating_student_ids(pool, course, Some(section)).await?
            }
            (Some("Group"), Some(group)) => {
                canvas_db::submissions_rows::group_member_user_ids(pool, group).await?
            }
            _ => return Ok(()),
        })
    } else {
        None
    };
    let students: Vec<(i64, Option<chrono::NaiveDateTime>)> = sqlx::query_as(
        "SELECT s.user_id,s.cached_due_date FROM public.submissions s WHERE s.assignment_id=$1
        AND s.workflow_state='unsubmitted' AND ($2::bigint[] IS NULL OR s.user_id=ANY($2))
        AND NOT EXISTS(SELECT 1 FROM public.asset_user_accesses x WHERE x.user_id=s.user_id
            AND x.asset_code=$3 AND x.last_access>=$4) ORDER BY s.id",
    )
    .bind(assignment)
    .bind(users)
    .bind(format!("assignment_{assignment}"))
    .bind(now - chrono::TimeDelta::days(3))
    .fetch_all(pool)
    .await?;
    let root_account = canvas_db::accounts::find(pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = canvas_web_core::Ctx::for_service(
        super::super::app(),
        super::Clock::Frozen(now.and_utc()),
        root_account,
    );
    let base = mail::base_url(&ctx);
    let link = format!("{base}/courses/{course}/assignments/{assignment}");
    let err = |e: canvas_web_core::api::Fallback| JobError::new(e.0);
    for (user, due) in students {
        let Some((note, plan)) =
            mail::plan_context(pool, "Upcoming Assignment Alert", &[user], root, &[course])
                .await
                .map_err(err)?
        else {
            continue;
        };
        let zones = mail::Zones::load(pool, &[user], root).await.map_err(err)?;
        let zone = zones.of(user);
        let date = due
            .map(|d| {
                canvas_serializers::locked_for::datetime_string_event(
                    zone.utc_to_local(d),
                    zone.utc_to_local(now),
                )
            })
            .unwrap_or_default();
        let subject = format!("Upcoming Due Date - {title}, {name}");
        let body = format!(
            "\nYour assignment {title} is due on {date}. Click the following link to visit your assignment and get it in on time:\n{link}\n"
        );
        let footer = format!("<a href=\"{link}\">\n    View the assignment\n  </a>");
        let inner = format!(
            "\n<p>Your assignment {} is due on {date}.</p>\n<p>\n  <a href=\"{link}\">\n    Click here to visit your assignment and get it in on time!\n  </a>\n</p>\n",
            html_escape(&title)
        );
        let rendered = zones.render(&plan, || Rendered {
            subject: subject.clone(),
            body: mail::with_footer(&base, &body),
            html_body: mail::layout(&base, &inner, Some(&footer)),
            url: Some(link.clone()),
            from_name: Some(name.clone()),
            reply_to_name: None,
        });
        mail::write_notice(
            pool,
            &note,
            &plan,
            ("Assignment", assignment),
            Some(root),
            &rendered,
            now,
            |_| (subject.clone(), Some(link.clone()), body.clone()),
        )
        .await
        .map_err(err)?;
    }
    Ok(())
}
