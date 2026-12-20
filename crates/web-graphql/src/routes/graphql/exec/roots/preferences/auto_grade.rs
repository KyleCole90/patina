//! AutoGradeSubmission reports every eligibility error in Rails order.
//! This distribution's CedarClient.enabled? is false, so there is always
//! at least one assignment issue and no orchestration job is scheduled.
use super::*;
use crate::routes::speedgrader::{common::SgPerm, json as sg, submission_text};
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;

const FAILED: &str = "An unexpected error occurred while grading.";
const MAX_ESSAY: usize = 13_500;
const MAX_RUBRIC: usize = 1_000;

struct Issues {
    locale: String,
    errors: Vec<String>,
}

impl Issues {
    fn issue(&mut self, message: &str) {
        self.errors
            .push(crate::i18n::t_inferred(&self.locale, message, &[]));
    }

    fn length(&mut self, message: &str, max: usize) {
        self.errors.push(crate::i18n::t_inferred(
            &self.locale,
            message,
            &[("max", &crate::i18n::delimited(&self.locale, max as i64))],
        ));
    }

    fn assignment(&mut self, description: Option<&str>, rubric: Option<&Value>) -> Option<()> {
        self.issue("Grading assistance is not available right now.");
        let mut missing = false;
        let mut long_name = false;
        let mut long_rating = false;
        if let Some(criteria) = rubric {
            for criterion in criteria.as_array()? {
                let key = if !criterion["learning_outcome_id"].is_null() {
                    "description"
                } else {
                    "long_description"
                };
                long_name |= criterion["description"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .count()
                    > MAX_RUBRIC;
                for rating in criterion["ratings"].as_array()? {
                    missing |= rating[key].as_str().unwrap_or_default().trim().is_empty();
                    long_rating |= rating["long_description"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .count()
                        > MAX_RUBRIC;
                }
            }
        } else {
            self.issue("No rubric is attached to this assignment.");
        }
        if missing {
            self.issue("Rubric is missing rating description.");
        }
        let description = description.unwrap_or_default();
        if !description.trim().is_empty() && description.chars().count() > MAX_ESSAY {
            self.length(
                "Assignment description exceeds maximum length of %{max} characters.",
                MAX_ESSAY,
            );
        }
        if long_name {
            self.length(
                "Rubric category name exceeds maximum length of %{max} characters.",
                MAX_RUBRIC,
            );
        }
        if long_rating {
            self.length(
                "Rubric criterion description exceeds maximum length of %{max} characters.",
                MAX_RUBRIC,
            );
        }
        Some(())
    }

    async fn submission(
        &mut self,
        req: &GqlRequest,
        sub: &db::SgSubmission,
    ) -> Result<(), Fallback> {
        let ctx = &req.call.ctx;
        let pool = ctx.app.db.default_pool();
        let upload = sub.submission_type.as_deref() == Some("online_upload");
        let text = sub.submission_type.as_deref() == Some("online_text_entry");
        let body = sub.body.as_deref().unwrap_or_default();
        let attempt = sub.attempt.unwrap_or_default();
        if attempt < 1 || (text && body.trim().is_empty()) {
            self.issue("No essay submission found.");
            return Ok(());
        }
        let ids = sg::parse_sub_attachment_ids(sub.attachment_id, sub.attachment_ids.as_deref());
        let files = db::attachments_by_ids(pool, &ids).await.map_err(db_err)?;
        let perm = SgPerm::load(&req.call, &GroupScope::default()).await?;
        let mut extract = false;
        if upload {
            let linked = db::submission_attachment_associations(pool, &[sub.id], &ids)
                .await
                .map_err(db_err)?;
            let attached: Vec<_> = files
                .iter()
                .filter(|f| linked.contains(&(sub.id, f.id)))
                .collect();
            if attached.is_empty() {
                self.issue("No essay submission found.");
                return Ok(());
            }
            extract = perm
                .site_admin_flag("grading_assistance_file_uploads")
                .await?;
            if !extract {
                self.issue("Grading assistance is disabled for file uploads.");
            }
            if attached.iter().any(|f| {
                !matches!(
                    crate::file_store::mimetype(f.filename.as_deref().unwrap_or_default()),
                    "application/pdf"
                        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                        | "application/x-docx"
                )
            }) {
                self.issue("Only PDF and DOCX files are supported.");
            }
        } else if !text {
            self.issue("Submission must be a text entry type or file upload.");
        }
        let words = word_count(req, sub, &files, &perm).await?.unwrap_or_default();
        if words < 5 {
            self.issue("Submission must be at least 5 words.");
        }
        let essay = if extract {
            let env = canvas_jobs::worker::Env {
                pool,
                flags: &ctx.app.flags,
                local: ctx.app.test_mode,
                now: &|| ctx.clock.now_naive(),
            };
            submission_text::read_or_extract(&env, sub.id, attempt)
                .await
                .map_err(|e| Fallback::after_write(e.message))?
        } else {
            body.to_owned()
        };
        if canvas_a11y::sanitize::strip_tags(&essay).chars().count() > MAX_ESSAY {
            self.length(
                "Submission text exceeds maximum length of %{max} characters.",
                MAX_ESSAY,
            );
        }
        Ok(())
    }
}

pub(in super::super) async fn submission_issues(
    req: &GqlRequest,
    id: i64,
) -> Result<Vec<String>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let sub = db::find_submission_by_id(pool, id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let locale =
        crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let mut issues = Issues {
        locale,
        errors: vec![],
    };
    issues.submission(req, &sub).await?;
    Ok(issues.errors)
}

pub(super) async fn apply(req: &GqlRequest, field: &Sel, input: &Value) -> Outcome {
    let raw = helpers::id_text(&input["submissionId"]);
    let id = match helpers::prepare_relay_or_legacy_id(&raw, "Submission") {
        helpers::Prepared::Id(id) => {
            crate::api::find::find_id(&id)?.unwrap_or(crate::api::find::NO_ROW)
        }
        helpers::Prepared::WrongType => return localized(req, field, FAILED).await,
        helpers::Prepared::InvalidInput => {
            let msg = format!(
                "Invalid input: {}",
                crate::api::raised::ruby_inspect_str(&raw)
            );
            return settings::failure(req, field, &msg);
        }
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = db::find_submission_by_id(pool, id).await.map_err(db_err)? else {
        return localized(req, field, FAILED).await;
    };
    let assignment = db::assignment_by_id(pool, sub.assignment_id)
        .await
        .map_err(db_err)?;
    let mut rubric = None;
    if let Some(a) = &assignment
        && let Some(assoc) = db::active_rubric_association_for_assignment(pool, a.id)
            .await
            .map_err(db_err)?
        && let Some(row) = db::find_rubric(pool, assoc.rubric_id)
            .await
            .map_err(db_err)?
    {
        rubric = Some(sg::decode_yaml_or(row.data.as_deref(), json!([])));
    }
    let locale =
        crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let mut issues = Issues {
        locale,
        errors: vec![],
    };
    if issues
        .assignment(
            assignment.as_ref().and_then(|a| a.description.as_deref()),
            rubric.as_ref(),
        )
        .is_none()
    {
        return localized(req, field, FAILED).await;
    }
    issues.submission(req, &sub).await?;
    settings::failure(
        req,
        field,
        &format!(
            "Auto-grading failed due to the following issue(s): {}",
            issues.errors.join(", ")
        ),
    )
}

/// Submission#word_count returns nil when there is no body or versioned file.
async fn word_count(
    req: &GqlRequest,
    sub: &db::SgSubmission,
    files: &[db::SgAttachmentRow],
    perm: &SgPerm<'_>,
) -> Result<Option<i32>, Fallback> {
    if let Some(body) = sub.body.as_deref()
        && !matches!(sub.submission_type.as_deref(), Some("online_upload" | "online_quiz"))
    {
        return Ok(Some(match sub.body_word_count {
            Some(count) if perm.site_admin_flag("use_body_word_count").await? => count,
            _ => canvas_jobs::registry::submission_word_count(body),
        }));
    }
    let groups: Vec<_> = files
        .iter()
        .filter(|f| f.context_type.as_deref() == Some("Group"))
        .filter_map(|f| f.context_id)
        .collect();
    let pool = req.call.ctx.app.db.default_pool();
    let memberships = db::user_group_memberships(pool, &[sub.user_id], &groups)
        .await
        .map_err(db_err)?
        .into_iter()
        .collect();
    let mut attached = files.iter()
        .filter(|f| sg::versioned_attachment_allowed(sub, sub.assignment_id, f, &memberships))
        .peekable();
    Ok(attached.peek().is_some().then(|| attached.filter_map(|f| f.word_count).sum()))
}

pub(in super::super) async fn submission_word_count(req: &GqlRequest, id: i64) -> Result<Option<i32>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = db::find_submission_by_id(pool, id).await.map_err(db_err)? else {
        return Ok(None);
    };
    let ids = sg::parse_sub_attachment_ids(sub.attachment_id, sub.attachment_ids.as_deref());
    let files = db::attachments_by_ids(pool, &ids).await.map_err(db_err)?;
    let perm = SgPerm::load(&req.call, &GroupScope::default()).await?;
    word_count(req, &sub, &files, &perm).await
}
