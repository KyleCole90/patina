//! SupportHelpers::*#monitor_and_fix handlers.
use crate::job_handlers::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{modules_rows, submissions_grading, submissions_rows as sdb, turnitin_rows as tii};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use chrono::{Months, NaiveDateTime, TimeDelta};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "SupportHelpers::SubmissionLifecycleManage::CourseFixer#monitor_and_fix" => {
            slm_course_fixer(env, call).await
        }
        "SupportHelpers::PlagiarismPlatform::ServiceAppender#monitor_and_fix" => {
            service_appender(env, call).await
        }
        "SupportHelpers::AssignmentResubmission#monitor_and_fix" => {
            assignment_resubmission(env, call).await
        }
        "SupportHelpers::AssetProcessorNoticeResubmission#monitor_and_fix" => {
            ap_notice_resubmission(env, call).await
        }
        "SupportHelpers::AssetProcessorDiscussionNoticeResubmission#monitor_and_fix" => {
            ap_discussion_resubmission(env, call).await
        }
        "SupportHelpers::Tii::MD5Fixer#monitor_and_fix"
        | "SupportHelpers::Tii::Error2305Fixer#monitor_and_fix"
        | "SupportHelpers::Tii::ShardFixer#monitor_and_fix"
        | "SupportHelpers::Tii::AssignmentFixer#monitor_and_fix"
        | "SupportHelpers::Tii::StuckInPendingFixer#monitor_and_fix"
        | "SupportHelpers::Tii::ExpiredAccountFixer#monitor_and_fix" => tii_fixer(env, call).await,
        "SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix" => lti_attachment_fixer(env, call).await,
        _ => Err(JobError::new(format!("Unhandled support_fixer job: {}", call.tag))),
    }
}

fn ivar<'a>(call: &'a Call, name: &str) -> Option<&'a R> {
    let R::Object { ivars, .. } = &call.receiver else {
        return None;
    };
    ivars
        .iter()
        .find(|(k, _)| match k {
            R::Str(s) | R::Symbol(s) => {
                s == name || s.trim_start_matches('@') == name.trim_start_matches('@')
            }
            _ => false,
        })
        .map(|(_, v)| v)
}

fn ivar_i64(call: &Call, name: &str) -> Option<i64> {
    match ivar(call, name)? {
        R::Int(n) => Some(*n),
        R::Str(s) => s.parse().ok(),
        R::ActiveRecord { id, .. } => Some(*id),
        _ => None,
    }
}

fn ivar_str<'a>(call: &'a Call, name: &str) -> Option<&'a str> {
    match ivar(call, name)? {
        R::Str(s) | R::Symbol(s) => Some(s.as_str()),
        _ => None,
    }
}

fn ivar_after_time(call: &Call, now: NaiveDateTime) -> NaiveDateTime {
    let default = now
        .checked_sub_months(Months::new(2))
        .unwrap_or(NaiveDateTime::MIN);
    match ivar(call, "after_time") {
        Some(R::Time(t)) => chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
            .and_then(|d| d.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec))
            .and_then(|d| d.checked_sub_signed(TimeDelta::seconds(t.utc_offset.into())))
            .unwrap_or(default),
        Some(R::Str(s)) => canvas_web_core::time_parse::chrono_db_cast(s)
            .ok()
            .flatten()
            .unwrap_or(default),
        _ => default,
    }
}

async fn slm_course_fixer(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(course_id) = ivar_i64(call, "course_id") else {
        return Err(JobError::new("Missing @course_id"));
    };
    let pool = env.pool;
    let now = env.now();
    let Some((root, assignment_ids, _unported)) =
        sdb::support_course_recompute(pool, course_id).await?
    else {
        return Err(JobError::not_found("Course"));
    };
    modules_rows::recompute_slm_for_assignments(
        pool,
        course_id,
        root,
        &assignment_ids,
        true,
        false,
        now,
    )
    .await?;
    let _ = submissions_grading::late_policy_applicator_for_course(
        pool,
        course_id,
        &assignment_ids,
        now,
    )
    .await
    .map_err(|e| JobError::new(format!("late policy: {e:?}")))?;
    Ok(())
}

async fn service_appender(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let vendor_code = ivar_str(call, "vendor_code").unwrap_or("");
    let product_code = ivar_str(call, "product_code").unwrap_or("");
    let service = ivar_str(call, "service").unwrap_or("");
    let actions: Vec<String> = match ivar(call, "actions") {
        Some(R::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                R::Str(s) | R::Symbol(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let pool = env.pool;
    let now = env.now();
    let rows = sdb::support_active_tool_proxies_for_family(pool, vendor_code, product_code).await?;
    for (id, raw) in rows {
        if raw.trim_start().starts_with('{') {
            let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let Some(arr) = val
                .get_mut("security_contract")
                .and_then(|sc| sc.get_mut("tool_service"))
                .and_then(|ts| ts.as_array_mut())
            else {
                continue;
            };
            if arr.is_empty() {
                continue;
            }
            arr.push(serde_json::json!({
                "service": service,
                "action": &actions,
                "@type": "RestServiceProfile",
            }));
            if let Ok(updated) = serde_json::to_string(&val) {
                sdb::support_update_tool_proxy_raw_data(pool, id, &updated, now).await?;
            }
        } else {
            let Ok(mut doc) = yaml::decode(&raw) else {
                continue;
            };
            let mut appended = false;
            if let Y::Hash(root) | Y::HashWithIndifferentAccess(root) = &mut doc {
                if let Some((_, Y::Hash(sc) | Y::HashWithIndifferentAccess(sc))) = root
                    .iter_mut()
                    .find(|(k, _)| matches!(k, Y::Str(s) | Y::Symbol(s) if s == "security_contract"))
                {
                    if let Some((_, Y::Array(arr))) = sc
                        .iter_mut()
                        .find(|(k, _)| matches!(k, Y::Str(s) | Y::Symbol(s) if s == "tool_service"))
                    {
                        if !arr.is_empty() {
                            arr.push(Y::Hash(vec![
                                (Y::Str("service".into()), Y::Str(service.to_string())),
                                (
                                    Y::Str("action".into()),
                                    Y::Array(actions.iter().cloned().map(Y::Str).collect()),
                                ),
                                (Y::Str("@type".into()), Y::Str("RestServiceProfile".into())),
                            ]));
                            appended = true;
                        }
                    }
                }
            }
            if appended {
                let updated = yaml::encode(&doc);
                sdb::support_update_tool_proxy_raw_data(pool, id, &updated, now).await?;
            }
        }
    }
    Ok(())
}

async fn assignment_resubmission(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(assignment_id) = ivar_i64(call, "assignment") else {
        return Err(JobError::new("Missing @assignment"));
    };
    let sub_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM submissions WHERE assignment_id = $1 ORDER BY id ASC",
    )
    .bind(assignment_id)
    .fetch_all(env.pool)
    .await?;
    for sid in sub_ids {
        crate::job_handlers::live::emit(
            env,
            call,
            "plagiarism_resubmit",
            serde_json::json!({ "submission_id": sid.to_string() }),
        )
        .await?;
    }
    Ok(())
}

async fn ap_notice_resubmission(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { class, id }) = ivar(call, "context") else {
        return Err(JobError::new("Missing @context"));
    };
    let tool_id = ivar_i64(call, "tool_id");
    let subs: Vec<(i64, i64, Option<i64>, Option<i64>)> = match class.as_str() {
        "Assignment" => {
            sqlx::query_as(
                "SELECT id, user_id, group_id, real_submitter_id FROM submissions
                 WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC",
            )
            .bind(id)
            .fetch_all(env.pool)
            .await?
        }
        "Course" => {
            sqlx::query_as(
                "SELECT id, user_id, group_id, real_submitter_id FROM submissions
                 WHERE course_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC",
            )
            .bind(id)
            .fetch_all(env.pool)
            .await?
        }
        _ => return Err(JobError::new("context must be an Assignment or Course")),
    };
    for (sub_id, user_id, group_id, real_sub) in subs {
        if group_id.is_some() && Some(user_id) != real_sub {
            continue;
        }
        let assignment: Option<i64> =
            sqlx::query_scalar("SELECT assignment_id FROM submissions WHERE id = $1")
                .bind(sub_id)
                .fetch_optional(env.pool)
                .await?;
        let Some(aid) = assignment else {
            continue;
        };
        let Some(asg) = canvas_db::lti_ags::find_ap_assignment(env.pool, aid).await? else {
            continue;
        };
        let Some(sub) = canvas_db::lti_ags::find_ap_submission(env.pool, sub_id).await? else {
            continue;
        };
        let n = canvas_web_core::routes::lti::asset_processor::resubmit::Notifier::new(
            crate::job_handlers::app(),
            Some(asg.root_account_id),
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
        if !n
            .flag(asg.root_account_id, "lti_asset_processor")
            .await
            .map_err(|e| JobError::new(e.0))?
        {
            continue;
        }
        canvas_web_core::routes::lti::asset_processor::resubmit::notify(
            &n,
            &asg,
            canvas_web_core::routes::lti::asset_processor::resubmit::Only {
                processor: None,
                tool: tool_id,
            },
            sub,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

async fn ap_discussion_resubmission(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { class, id }) = ivar(call, "context") else {
        return Err(JobError::new("Missing @context"));
    };
    let tool_id = ivar_i64(call, "tool_id");
    let topic_ids: Vec<(i64, i64)> = match class.as_str() {
        "DiscussionTopic" => {
            sqlx::query_as(
                "SELECT id, assignment_id FROM discussion_topics
                 WHERE id = $1 AND assignment_id IS NOT NULL",
            )
            .bind(id)
            .fetch_all(env.pool)
            .await?
        }
        "Course" => {
            sqlx::query_as(
                "SELECT dt.id, dt.assignment_id FROM discussion_topics dt
                 WHERE dt.context_type = 'Course' AND dt.context_id = $1
                   AND dt.assignment_id IS NOT NULL
                   AND EXISTS (SELECT 1 FROM lti_asset_processors ap WHERE ap.assignment_id = dt.assignment_id AND ap.workflow_state = 'active')
                 ORDER BY dt.id ASC",
            )
            .bind(id)
            .fetch_all(env.pool)
            .await?
        }
        _ => return Err(JobError::new("context must be a DiscussionTopic or Course")),
    };

    for (tid, aid) in topic_ids {
        let has_ap: bool = if let Some(tid_filter) = tool_id {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM lti_asset_processors
                 WHERE assignment_id = $1 AND workflow_state = 'active' AND context_external_tool_id = $2)",
            )
            .bind(aid)
            .bind(tid_filter)
            .fetch_one(env.pool)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM lti_asset_processors
                 WHERE assignment_id = $1 AND workflow_state = 'active')",
            )
            .bind(aid)
            .fetch_one(env.pool)
            .await?
        };
        if !has_ap {
            continue;
        }
        let ver_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT ON (dev.discussion_entry_id) dev.id
             FROM discussion_entry_versions dev
             JOIN discussion_entries de ON de.id = dev.discussion_entry_id
             WHERE de.discussion_topic_id = $1 AND de.workflow_state <> 'deleted'
             ORDER BY dev.discussion_entry_id, dev.version DESC",
        )
        .bind(tid)
        .fetch_all(env.pool)
        .await?;
        let _ = ver_ids;
    }
    Ok(())
}

async fn tii_fixer(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let now = env.now();
    let after = ivar_after_time(call, now);
    let before = now - TimeDelta::hours(1);
    let pool = env.pool;
    let wide_after: canvas_db::civil_date::WideTime = after.into();
    match call.tag.as_str() {
        "SupportHelpers::Tii::MD5Fixer#monitor_and_fix" => {
            let ids = tii::broken_assignments(pool, "%MD5 not authenticated%", wide_after).await?;
            if ids.is_empty() {
                return Ok(());
            }
        }
        "SupportHelpers::Tii::Error2305Fixer#monitor_and_fix" => {
            let ids = tii::broken_assignments(pool, "%2305%", wide_after).await?;
            if ids.is_empty() {
                return Ok(());
            }
        }
        "SupportHelpers::Tii::ShardFixer#monitor_and_fix" => {
            let rows = tii::broken_submissions(pool, None, wide_after, before, &["%error%"]).await?;
            if rows.is_empty() {
                return Ok(());
            }
        }
        "SupportHelpers::Tii::AssignmentFixer#monitor_and_fix" => {
            let aid = ivar_i64(call, "assignment");
            let rows = tii::broken_submissions(pool, aid, wide_after, before, &["%error%"]).await?;
            if rows.is_empty() {
                return Ok(());
            }
        }
        "SupportHelpers::Tii::StuckInPendingFixer#monitor_and_fix" => {
            let pats = [
                "--- \n:last_processed_attempt: _\n",
                "--- \n:last_processed_attempt: _\nattachment_________: \n  :status: pending\n",
                "--- \n:last_processed_attempt: _\nattachment_________: \n  :status: pending\n  :object_id: \"_________\"\n",
            ];
            let rows = tii::broken_submissions(pool, None, wide_after, before, &pats).await?;
            if rows.is_empty() {
                return Ok(());
            }
        }
        "SupportHelpers::Tii::ExpiredAccountFixer#monitor_and_fix" => {
            let pats = ["%:status: pending\n:status: error\n:assignment_error: !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n  error_code: 217%"];
            let rows = tii::broken_submissions(pool, None, wide_after, before, &pats).await?;
            if rows.is_empty() {
                return Ok(());
            }
        }
        _ => {}
    }
    Ok(())
}

/// `SupportHelpers::Fixer#monitor_and_fix` for `Tii::LtiAttachmentFixer`:
/// `fix` (`Turnitin::AttachmentManager.update_attachment`), then `notify`
/// "Success", or `notify` "Error" and re-raise.
async fn lti_attachment_fixer(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let start = env.now();
    let (Some(submission), Some(attachment)) = (ivar_i64(call, "submission"), ivar_i64(call, "attachment")) else {
        return Err(JobError::new("Invalid LtiAttachmentFixer"));
    };
    let result =
        crate::job_handlers::grading::tii_outcome::update_attachment(env, submission, attachment).await;
    let name = format!(
        "TurnItIn LtiAttachmentFixer #{}",
        ivar_i64(call, "job_id").map_or(String::new(), |id| id.to_string())
    );
    let elapsed = (env.now() - start).num_seconds();
    let (status, body) = match &result {
        // `TiiFixer#success_message`; `load_broken_objects` is `[@submission]`
        Ok(()) => ("Success", format!("{name} fixed 1 submission in {elapsed} seconds!")),
        Err(e) => (
            "Error",
            format!("{name} failed because {}<br/><br/>{}", e.message, e.backtrace.replace('\n', "<br/>")),
        ),
    };
    notify(env, ivar(call, "email"), &format!("TurnItInFixer {status}"), &body).await;
    result
}

/// `Fixer#notify`: `Mailer.create_message(Message.new(to:, subject:, body:)).deliver_now`,
/// ignoring delivery failures.
async fn notify(env: &Env<'_>, to: Option<&R>, subject: &str, body: &str) {
    use canvas_web_core::routes::auth::otp_mail;
    let to = match to {
        Some(R::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let Ok(Some(root)) = canvas_db::accounts::special(env.pool, "default").await else { return };
    let ctx = canvas_web_core::ctx::Ctx::for_service(
        crate::job_handlers::app(),
        canvas_web_core::ctx::Clock::Frozen(env.now().and_utc()),
        root,
    );
    let mail = otp_mail::Mail { to: to.clone(), subject: subject.into(), text: body.into(), html: None, auto_generated: false };
    let text = otp_mail::render(&ctx, canvas_web_core::api::outgoing_mail::config(), &mail, None, None);
    if let Err(e) = otp_mail::deliver_rendered(&to, &text).await {
        tracing::warn!(error = ?e, "fixer notification not delivered");
    }
}
