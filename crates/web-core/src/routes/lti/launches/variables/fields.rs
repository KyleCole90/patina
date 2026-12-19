//! The context, user, and assignment substitutions shared by both launch protocols.
use super::super::{account_flag_enabled, compute_lti_roles, db, eula, lti_user_avatar_url};
use super::*;
use canvas_db::lti_gates_rows as rows;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

pub fn setting(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(raw) = raw else {
        return Ok(Value::Null);
    };
    crate::api::raised::yaml_as_json(&crate::api::raised::yaml(raw)?)
}

pub fn joined(ids: &[i64]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub async fn grading_scheme(pool: &canvas_db::PgPool, id: i64) -> Result<String, Fallback> {
    use canvas_db::submissions_grading::GradingStandardData;
    let standard = match canvas_db::discussions_store::course_grading_standard_id(pool, id).await? {
        Some(id) => canvas_db::gradebook_rows::find_grading_standard(pool, id).await?,
        None => None,
    };
    let scheme = standard
        .and_then(|s| {
            GradingStandardData::from_yaml(
                s.data.as_deref(),
                s.version,
                s.points_based,
                s.scaling_factor,
            )
        })
        .unwrap_or_else(GradingStandardData::default_scheme);
    let values: Vec<_> = scheme
        .ordered_scheme
        .into_iter()
        .map(|(name, v)| json!({"name":name,"value":v as f64 / 1_000_000.0}))
        .collect();
    Ok(Value::Array(values).to_string())
}

impl Vars13 {
    pub fn set(&mut self, key: &'static str, value: impl ToString) {
        self.vals.push((key, Val::Text(value.to_string())));
    }

    pub fn optional(&mut self, key: &'static str, value: Option<impl ToString>) {
        self.vals.push((key, Val::of(value.map(|v| v.to_string()))));
    }

    pub async fn fields(
        &mut self,
        ctx: &crate::ctx::Ctx,
        c: &eula::LaunchCtx,
        tool: &db::ExternalToolRow,
        host: &str,
        origin: &str,
        uid: i64,
        assignment: Option<i64>,
        tag: Option<i64>,
    ) -> Result<(), Fallback> {
        let pool = ctx.app.db.default_pool();
        let date_time = if tool.lti_version == "1.3" {
            "%Y-%m-%dT%H:%M:%SZ"
        } else {
            "%Y-%m-%d %H:%M:%S UTC"
        };
        let shard = canvas_db::default_shard_id(pool).await?;
        let cid = (c.kind == "Course").then_some(c.id);
        let pid = ctx
            .login
            .as_ref()
            .and_then(|l| l.pseudonym.as_ref())
            .map(|p| p.id);
        let data =
            rows::substitutions(pool, c.root_account_id, c.account_id, cid, uid, pid).await?;
        let root = db::find_account(pool, c.root_account_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let user = canvas_db::lti13_launch::user(pool, uid)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let gid = canvas_db::shards::global_id(shard, c.id);
        let enc_key = ctx.app.encryption_keys.current();
        self.set("com.instructure.Context.globalId", gid);
        self.optional(
            "com.instructure.Context.uuid",
            if cid.is_some() {
                data.course_uuid.as_ref()
            } else {
                data.account_uuid.as_ref()
            },
        );
        let opaque = c
            .lti_context_id
            .clone()
            .unwrap_or_else(|| hmac_sha1_hex(&format!("{}_{gid}", c.kind.to_lowercase()), enc_key));
        self.set("Context.id", opaque);
        self.set("Message.documentTarget", "iframe");
        self.set("Message.locale", "en");
        self.optional("ToolConsumerInstance.guid", root.lti_guid.as_ref());
        self.set("Canvas.api.baseUrl", origin);
        self.set(
            "Canvas.externalTool.global_id",
            canvas_db::shards::global_id(shard, tool.id),
        );
        if let Some(tid) = tool.context_id {
            let path = if tool.context_type.as_deref() == Some("Course") {
                "courses"
            } else {
                "accounts"
            };
            self.set(
                "Canvas.externalTool.url",
                format!("{origin}/api/v1/{path}/{tid}/external_tools/{}", tool.id),
            );
        }
        self.set("Canvas.account.name", &data.account_name);
        self.optional("Canvas.account.sisSourceId", data.account_sis.as_deref());
        self.optional("Canvas.rootAccount.sisSourceId", data.root_sis.as_deref());
        self.optional("Canvas.root_account.sisSourceId", data.root_sis.as_deref());
        self.optional("vnd.Canvas.root_account.uuid", data.root_uuid.as_deref());
        let account = setting(data.account_settings.as_deref())?;
        self.set(
            "Canvas.account.horizonMode",
            account["horizon_account"].as_bool().unwrap_or(false),
        );
        self.set(
            "com.instructure.Account.usage_metrics_enabled",
            account_flag_enabled(ctx, c.root_account_id, "send_usage_metrics").await?,
        );
        if account_flag_enabled(
            ctx,
            crate::site_admin::id(ctx).await?,
            "new_quizzes_separators",
        )
        .await?
        {
            self.optional(
                "Canvas.account.decimal_separator",
                account
                    .pointer("/decimal_separator/value")
                    .and_then(Value::as_str),
            );
            self.optional(
                "Canvas.account.thousand_separator",
                account
                    .pointer("/thousand_separator/value")
                    .and_then(Value::as_str),
            );
        }
        self.set(
            "vnd.Canvas.OriginalityReport.url",
            "api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report",
        );
        self.set(
            "vnd.Canvas.submission.url",
            "api/lti/assignments/{assignment_id}/submissions/{submission_id}",
        );
        self.set(
            "vnd.Canvas.submission.history.url",
            "api/lti/assignments/{assignment_id}/submissions/{submission_id}/history",
        );
        self.optional("com.instructure.RCS.app_host", ctx.rcs_host.as_ref());
        self.set(
            "com.instructure.PostMessageToken",
            super::super::super::crypto::random_uuid_v4(),
        );
        if let Some(pid) = pid {
            let payload = format!(
                "{}-{pid}-{}-{}",
                tool.id,
                ctx.clock.now().timestamp(),
                random_hex(8)
            );
            self.set(
                "Canvas.logoutService.url",
                format!(
                    "{origin}/api/lti/v1/logout_service/{payload}-{}",
                    hmac_sha1_hex(&payload, enc_key)
                ),
            );
        }
        let roles = compute_lti_roles(pool, uid, cid, c.account_id, c.root_account_id).await?;
        let all = eula::all_roles_lti13(pool, uid, cid, c.account_id, c.root_account_id).await?;
        let admin = all
            .iter()
            .any(|r| r.ends_with("institution/person#Administrator"));
        self.set("Canvas.user.isRootAccountAdmin", admin);
        let mut adminable =
            joined(&rows::administered_accounts(pool, c.root_account_id, uid).await?);
        if adminable.len() > 40_000 {
            let end = adminable[..39_991].rfind(',').unwrap_or_default();
            adminable.truncate(end);
            adminable.push_str(",truncated");
        }
        self.set("Canvas.user.adminableAccounts", adminable);
        let mut current = data.roles.clone();
        if roles.roles.contains("Administrator") {
            current.push("Account Admin".into());
        }
        current.dedup();
        self.set("Canvas.membership.roles", current.join(","));
        let lis = all
            .iter()
            .filter(|r| {
                r.contains("membership#") || r.ends_with("institution/person#Administrator")
            })
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(",");
        self.set("com.Instructure.membership.roles", lis);
        self.set("Membership.role", all.join(","));
        self.set("com.instructure.User.allRoles", all.join(","));
        self.set("Canvas.xuser.allRoles", &roles.ext_roles);
        self.set(
            "com.instructure.User.student_view",
            data.roles.iter().any(|r| r == "StudentViewEnrollment"),
        );
        self.set("User.id", uid);
        self.optional(
            "Person.name.display",
            data.short_name.as_ref().or(user.name.as_ref()),
        );
        self.optional(
            "com.instructure.Person.name_sortable",
            user.sortable_name.as_ref(),
        );
        self.optional("com.instructure.Person.pronouns", data.pronouns.as_deref());
        self.optional(
            "vnd.instructure.User.current_uuid",
            data.user_uuid.as_deref(),
        );
        self.optional("vnd.instructure.User.uuid", data.user_uuid.as_deref());
        self.optional("Canvas.user.loginId", data.login.as_deref());
        self.optional("User.username", data.login.as_deref());
        self.optional("Canvas.user.sisSourceId", data.sis_user.as_ref());
        self.optional("Person.sourcedId", data.sis_user.as_ref());
        self.optional(
            "Canvas.user.sisIntegrationId",
            data.sis_integration.as_ref(),
        );
        self.optional("vnd.Canvas.Person.email.sis", data.sis_email.as_ref());
        let prefs = setting(data.preferences.as_deref())?;
        self.set(
            "Canvas.user.prefersHighContrast",
            prefs["use_high_contrast"].as_bool().unwrap_or(false),
        );
        self.set(
            "Canvas.user.prefersDyslexicFont",
            prefs["use_dyslexic_font"].as_bool().unwrap_or(false),
        );
        let email = canvas_db::lti13_launch::email(pool, uid).await?;
        self.optional("Person.email.primary", email.as_deref());
        let file_assoc =
            account_flag_enabled(ctx, c.root_account_id, "file_association_access").await?;
        self.set(
            "User.image",
            lti_user_avatar_url(
                uid,
                user.avatar_image_url.as_deref(),
                user.avatar_image_source.as_deref(),
                email.as_deref(),
                host,
                file_assoc,
            ),
        );
        let (tz, root_tz) =
            canvas_db::gradebook_rows::user_and_root_time_zones(pool, uid, c.root_account_id)
                .await?;
        self.set(
            "Person.address.timezone",
            CalTz::for_request(tz.as_deref(), root_tz.as_deref())?.iana,
        );
        let mut history = rows::user_id_history(pool, uid).await?;
        let (_, current) = db::user_lti_ids(pool, uid).await?;
        if let Some(id) = current {
            history.push(id);
        } else if tool.lti_version != "1.3" {
            // A legacy launch already obtained the opaque identifier.
            history.push(hmac_sha1_hex(
                &format!("user_{}", canvas_db::shards::global_id(shard, uid)),
                enc_key,
            ));
        }
        history.dedup();
        self.set("com.instructure.user.lti_1_1_id.history", history.join(","));
        let env = canvas_flags::Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(crate::site_admin::id(ctx).await?),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: ctx.app.test_mode,
        };
        let target = cid
            .map(canvas_db::feature_flags::ContextRef::Course)
            .unwrap_or(canvas_db::feature_flags::ContextRef::Account(c.account_id));
        if let Some(target) = canvas_flags::Target::load(&env, target)
            .await
            .map_err(crate::api::raised::db_err)?
        {
            self.set(
                "com.instructure.Course.rce_studio_embed_improvements",
                env.feature_enabled(&target, "rce_studio_embed_improvements")
                    .await
                    .map_err(crate::api::raised::db_err)?,
            );
            if cid.is_some() {
                self.set(
                    "Canvas.course.aiQuizGeneration",
                    env.feature_enabled(&target, "new_quizzes_ai_quiz_generation")
                        .await
                        .map_err(crate::api::raised::db_err)?,
                );
            }
        }
        if let Some(cid) = cid {
            let course = setting(data.course_settings.as_deref())?;
            let mut observees = Vec::new();
            let mut sis_ids = Vec::new();
            for (id, lti, opaque) in
                canvas_db::lti13_launch::current_observee_ids(pool, uid, cid).await?
            {
                let observed_id = if tool.lti_version == "1.3" {
                    db::find_past_lti_user_id(pool, id, "Course", cid)
                        .await?
                        .or(lti)
                } else {
                    Some(opaque.unwrap_or_else(|| {
                        hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, id)), enc_key)
                    }))
                };
                if let Some(v) = observed_id {
                    observees.push(v);
                }
                if let Some(sis) =
                    canvas_db::lti13_launch::sis_pseudonym(pool, id, Some(cid), c.root_account_id)
                        .await?
                        .and_then(|p| p.sis_user_id)
                {
                    sis_ids.push(sis);
                }
            }
            self.set("com.instructure.User.observees", observees.join(","));
            self.set("com.instructure.Observee.sisIds", sis_ids.join(","));
            for (key, service) in [("Canvas.xapi.url", "xapi"), ("Caliper.url", "caliper")] {
                let payload = format!(
                    "{}-{uid}-{cid}-{}-{}",
                    tool.id,
                    ctx.clock.now().timestamp(),
                    random_hex(8)
                );
                self.set(
                    key,
                    format!(
                        "{origin}/api/lti/v1/{service}/{payload}-{}",
                        hmac_sha1_hex(&payload, enc_key)
                    ),
                );
            }
            self.set(
                "Canvas.membership.concludedRoles",
                "urn:lti:sysrole:ims/lis/None",
            );
            let previous = rows::prior_contexts(pool, cid).await?.join(",");
            self.set("Context.id.history", &previous);
            self.set("Canvas.course.previousContextIds.recursive", &previous);
            self.optional("vnd.instructure.Course.uuid", data.course_uuid.as_ref());
            for name in [
                "Canvas.course.sisSourceId",
                "CourseOffering.sourcedId",
                "CourseSection.sourcedId",
                "Context.sourcedId",
            ] {
                self.optional(name, data.course_sis.as_deref());
            }
            self.optional(
                "com.instructure.Course.integrationId",
                data.integration.as_ref(),
            );
            self.optional("Canvas.course.workflowState", data.workflow.as_ref());
            self.set(
                "Canvas.course.hideDistributionGraphs",
                course["hide_distribution_graphs"]
                    .as_bool()
                    .unwrap_or(false),
            );
            self.set(
                "Canvas.course.horizonMode",
                course["horizon_course"].as_bool().unwrap_or(false),
            );
            self.optional("Canvas.course.gradePassbackSetting", data.passback.as_ref());
            self.optional("Canvas.term.name", data.term_name.as_ref());
            self.optional("Canvas.term.id", data.term_id);
            for (key, date) in [
                ("Canvas.term.startAt", data.term_start),
                ("Canvas.term.endAt", data.term_end),
                ("Canvas.course.startAt", data.start_at),
                ("Canvas.course.endAt", data.conclude_at),
            ] {
                self.optional(key, date.map(|t| t.format(date_time).to_string()));
            }
            self.set(
                "com.instructure.Course.gradingScheme",
                grading_scheme(pool, cid).await?,
            );
            self.optional(
                "Canvas.enrollment.enrollmentState",
                roles.enrollment_state.as_deref(),
            );
            self.set("Canvas.course.sectionIds", joined(&data.sections));
            self.set("Canvas.course.sectionRestricted", data.restricted);
            self.set(
                "Canvas.course.sectionSisSourceIds",
                data.section_sis.join(","),
            );
            self.set(
                "com.instructure.User.sectionNames",
                json!(data.section_names),
            );
            self.set("com.instructure.Course.groupIds", joined(&data.groups));
            self.set(
                "Canvas.course.previousCourseIds",
                joined(&data.prior_courses),
            );
            self.set(
                "Canvas.course.previousContextIds",
                data.prior_contexts.join(","),
            );
            self.set(
                "ToolProxyBinding.memberships.url",
                format!("{origin}/api/lti/courses/{cid}/membership_service"),
            );
        }
        if let Some(id) = assignment {
            let a = rows::assignment_variables(pool, id, uid).await?;
            self.set("Canvas.assignment.id", a.id);
            if let Some(cid) = cid {
                let restricted =
                    account_flag_enabled(ctx, c.root_account_id, "restrict_quantitative_data")
                        .await?
                        && canvas_db::assignments_store::course_restrict_quantitative_data(
                            pool,
                            cid,
                            c.account_id,
                        )
                        .await?;
                let hide = if restricted {
                    let mut perm = crate::routes::modules::ModPerm::load_ctx(
                        ctx,
                        scope(uid, Some(cid), c.account_id),
                        None,
                        &[],
                        &[],
                    )
                    .await?;
                    !perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.accounts[&AccountId(c.account_id)],
                                Some(UserId(uid)),
                                "manage",
                            )
                        })
                        .await?
                } else {
                    false
                };
                self.set(
                    "com.instructure.Assignment.restrict_quantitative_data",
                    hide,
                );
            }
            self.optional(
                "com.instructure.Assignment.lti.id",
                a.lti_context_id.as_deref(),
            );
            self.optional("Canvas.assignment.title", a.title.as_deref());
            self.optional("ResourceLink.title", a.title.as_deref());
            self.optional("ResourceLink.id", a.resource_link_id.as_deref());
            if let Some(desc) = a.description.as_deref().filter(|d| !d.trim().is_empty()) {
                self.set("ResourceLink.description", desc);
            }
            let safe_description = a.description.map(|s| {
                let suffix = "... (truncated)";
                if s.chars().count() > 1000 {
                    s.chars().take(1000 - suffix.len()).collect::<String>() + suffix
                } else {
                    s
                }
            });
            for key in [
                "Canvas.assignment.description",
                "com.instructure.Assignment.description",
            ] {
                self.optional(key, safe_description.as_deref());
            }
            let mut history = match a.lti_context_id.as_deref() {
                Some(target) => rows::activity_history(pool, target).await?,
                None => Vec::new(),
            };
            if history.len() > 1000 {
                history[1000] = "truncated".into();
            }
            self.set("Activity.id.history", history.join(","));
            self.set(
                "CourseGroup.id",
                a.group_id.map(|id| id.to_string()).unwrap_or_default(),
            );
            self.optional("com.instructure.Group.id", a.group_id);
            self.optional("com.instructure.Group.name", a.group_name.as_ref());
            let settings = a
                .settings
                .as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()
                .map_err(crate::api::raised::db_err)?
                .unwrap_or_default();
            self.set(
                "Canvas.assignment.new_quizzes_type",
                settings
                    .pointer("/new_quizzes/type")
                    .and_then(Value::as_str)
                    .unwrap_or("graded_quiz"),
            );
            self.set(
                "Canvas.assignment.anonymous_participants",
                settings
                    .pointer("/new_quizzes/anonymous_participants")
                    .is_some_and(|v| match v {
                        Value::String(s) => !matches!(
                            s.to_ascii_lowercase().as_str(),
                            "" | "0" | "f" | "false" | "off"
                        ),
                        _ => !(v.is_null() || v == false || v == 0),
                    }),
            );
            self.set(
                "Canvas.assignment.lockdownEnabled",
                settings
                    .pointer("/lockdown_browser/require_lockdown_browser")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            );
            if a.submission_types
                .as_deref()
                .is_some_and(|v| v.split(',').any(|kind| kind == "online_upload"))
            {
                self.set(
                    "com.instructure.Assignment.allowedFileExtensions",
                    a.allowed_extensions.as_deref().unwrap_or_default(),
                );
            }
            self.optional("Canvas.assignment.pointsPossible", a.points_possible);
            self.optional("LineItem.resultValue.max", a.points_possible);
            self.set("Canvas.assignment.published", a.published);
            self.set("Canvas.assignment.hideInGradebook", a.hide_in_gradebook);
            self.set(
                "Canvas.assignment.omitFromFinalGrade",
                a.omit_from_final_grade,
            );
            self.set(
                "com.instructure.Assignment.anonymous_grading",
                a.anonymous_grading,
            );
            self.optional("Canvas.assignment.allowedAttempts", a.allowed_attempts);
            if data.roles.iter().any(|r| r == "StudentEnrollment") {
                self.optional("Canvas.assignment.submission.studentAttempts", a.attempt);
            }
            for (key, iso, res, date) in [
                (
                    "Canvas.assignment.unlockAt",
                    "Canvas.assignment.unlockAt.iso8601",
                    "ResourceLink.available.startDateTime",
                    a.unlock_at,
                ),
                (
                    "Canvas.assignment.lockAt",
                    "Canvas.assignment.lockAt.iso8601",
                    "ResourceLink.available.endDateTime",
                    a.lock_at,
                ),
                (
                    "Canvas.assignment.dueAt",
                    "Canvas.assignment.dueAt.iso8601",
                    "ResourceLink.submission.endDateTime",
                    a.due_at,
                ),
            ] {
                self.optional(key, date.map(|v| v.format(date_time).to_string()));
                if let Some(v) = date {
                    self.set(iso, v.format("%Y-%m-%dT%H:%M:%SZ"));
                    self.set(res, v.format("%Y-%m-%dT%H:%M:%S%.3fZ"));
                }
            }
            let admin = data.roles.iter().any(|r| {
                matches!(
                    r.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                )
            }) || admin;
            let earliest = if admin {
                a.due_dates.iter().flatten().min().copied()
            } else {
                a.user_due.or(a.due_at)
            };
            let latest = if admin {
                a.due_dates.iter().flatten().max().copied()
            } else {
                a.user_due
            }
            .or(a.due_at);
            let iso = |t: chrono::NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
            self.set(
                "Canvas.assignment.earliestEnrollmentDueAt.iso8601",
                earliest.map(iso).unwrap_or_default(),
            );
            self.optional("Canvas.assignment.dueAt.iso8601", latest.map(iso));
            let mut seen = std::collections::HashSet::new();
            self.set(
                "Canvas.assignment.allDueAts.iso8601",
                a.due_dates
                    .into_iter()
                    .filter(|d| seen.insert(*d))
                    .map(|d| d.map(iso).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        if let Some(id) = tag {
            self.set("Canvas.moduleItem.id", id);
            let item = canvas_db::modules_rows::content_tags_by_ids(pool, &[id])
                .await?
                .into_iter()
                .next();
            self.optional("Canvas.module.id", item.and_then(|t| t.context_module_id));
        }
        Ok(())
    }
}

pub fn scope(uid: i64, cid: Option<i64>, aid: i64) -> canvas_policy::enrollment_facts::GroupScope {
    canvas_policy::enrollment_facts::GroupScope {
        users: vec![UserId(uid)],
        accounts: vec![AccountId(aid)],
        courses: cid.map(CourseId).into_iter().collect(),
        ..Default::default()
    }
}

pub async fn available_resources(
    ctx: &crate::ctx::Ctx,
    uid: i64,
    value: &Value,
) -> Result<String, Fallback> {
    let entries = match value {
        Value::Object(o) => o.values().cloned().collect::<Vec<_>>(),
        Value::Array(a) => a.clone(),
        _ => return Ok(value.to_string()),
    };
    if let [one] = entries.as_slice()
        && let Some(id) = one
            .get("course_id")
            .and_then(Value::as_str)
            .and_then(|id| id.parse::<i64>().ok())
    {
        let pool = ctx.app.db.default_pool();
        let course = canvas_db::modules_rows::find_course(pool, id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let items: Vec<_> = match one["type"].as_str() {
            Some("module") => {
                use crate::routes::modules::{ModPerm, modules_visible_to};
                let mut perm =
                    ModPerm::load_ctx(ctx, scope(uid, Some(id), course.account_id), None, &[], &[])
                        .await?;
                modules_visible_to(pool, &mut perm, &course, Some(uid))
                    .await?
                    .into_iter()
                    .map(|m| json!({"id":m.id,"name":m.name}))
                    .collect()
            }
            Some("assignment_group") => rows::available_assignment_groups(pool, id)
                .await?
                .into_iter()
                .map(|(id, name)| json!({"id":id,"name":name}))
                .collect(),
            _ => entries,
        };
        return Ok(Value::Array(items).to_string());
    }
    Ok(Value::Array(entries).to_string())
}

impl Vars13 {
    pub fn brand_fields(
        &mut self,
        shell: &crate::page::Shell,
        origin: &str,
        settings: &Map<String, Value>,
    ) -> Result<(), Fallback> {
        let references = |needle: &str| settings.values().any(|v| v.to_string().contains(needle));
        let css = references("Canvas.css.common");
        if !css && !references("com.instructure.brandConfig") {
            return Ok(());
        }
        let failure = |e: &'static str| Fallback::raised("RuntimeError", e.to_string());
        let assets = crate::page::assets::get().map_err(failure)?;
        self.set(
            "com.instructure.brandConfigJSON.url",
            shell.brand_url(assets, "json", false),
        );
        self.set(
            "com.instructure.brandConfigJS.url",
            shell.brand_url(assets, "js", false),
        );
        self.optional(
            "com.instructure.brandConfigJSON",
            shell.brand.as_ref().map(|brand| brand.json.to_string()),
        );
        if css {
            let path = assets
                .css_url("common", &shell.css_variant(false))
                .map_err(failure)?;
            self.set("Canvas.css.common", format!("{origin}{path}"));
        }
        Ok(())
    }

    pub async fn request_fields(
        &mut self,
        ctx: &crate::ctx::Ctx,
        c: &eula::LaunchCtx,
        params: &crate::api::Params,
        settings: &Map<String, Value>,
        uid: i64,
    ) -> Result<(), Fallback> {
        use super::super::super::reg_services::ruby_to_s;
        use crate::routes::modules::ModPerm;

        if let Some(html) = params
            .get("editor_contents")
            .filter(|v| !v.trim().is_empty())
        {
            self.set("com.instructure.Editor.contents", html);
            self.optional("com.instructure.Editor.selection", params.get("selection"));
        }
        let input = params.tree_json();
        for (key, param) in [
            (
                "com.instructure.Course.accept_canvas_resource_types",
                "accept_canvas_resource_types",
            ),
            (
                "com.instructure.Course.canvas_resource_type",
                "canvas_resource_type",
            ),
            (
                "com.instructure.Course.canvas_resource_id",
                "canvas_resource_id",
            ),
            (
                "com.instructure.Course.allow_canvas_resource_selection",
                "allow_canvas_resource_selection",
            ),
            (
                "com.instructure.Course.available_canvas_resources",
                "available_canvas_resources",
            ),
        ] {
            let Some(v) = input.get(&format!("com_instructure_course_{param}")) else {
                self.optional(key, None::<String>);
                continue;
            };
            let value = match (param, v) {
                ("accept_canvas_resource_types", Value::Array(a)) => {
                    a.iter().map(ruby_to_s).collect::<Vec<_>>().join(",")
                }
                ("available_canvas_resources", _)
                    if settings.values().any(|v| v.to_string().contains(key)) =>
                {
                    available_resources(ctx, uid, v).await?
                }
                _ => ruby_to_s(v),
            };
            self.set(key, value);
        }
        if c.kind == "Course"
            && settings
                .values()
                .any(|v| v.to_string().contains("Canvas.group.contextIds"))
        {
            let pool = ctx.app.db.default_pool();
            let shard = canvas_db::default_shard_id(pool).await?;
            let mut ids = Vec::new();
            for (gid, opaque) in rows::user_course_groups(pool, c.id, uid).await? {
                let id = match opaque {
                    Some(id) => id,
                    None => {
                        let id = hmac_sha1_hex(
                            &format!("group_{}", canvas_db::shards::global_id(shard, gid)),
                            ctx.app.encryption_keys.current(),
                        );
                        canvas_db::lti_ags::set_group_lti_context_id(
                            pool,
                            gid,
                            &id,
                            ctx.clock.now_naive(),
                        )
                        .await?;
                        id
                    }
                };
                ids.push(id);
            }
            self.set("Canvas.group.contextIds", ids.join(","));
        }
        let mut perm = None;
        let cid = (c.kind == "Course").then_some(c.id);
        for raw in settings.values().map(Value::to_string) {
            for suffix in raw.split("Canvas.membership.permissions<").skip(1) {
                let Some((args, _)) = suffix.split_once('>') else {
                    continue;
                };
                let name = format!("Canvas.membership.permissions<{args}>");
                if self.permissions.contains_key(&name) {
                    continue;
                }
                let policy = match &mut perm {
                    Some(p) => p,
                    None => perm.insert(
                        ModPerm::load_ctx(ctx, scope(uid, cid, c.account_id), None, &[], &[])
                            .await?,
                    ),
                };
                let me = Some(UserId(uid));
                let granted = policy
                    .ask(|p| {
                        args.split(',')
                            .filter(|right| match cid {
                                Some(id) => p
                                    .facts
                                    .courses
                                    .get(&CourseId(id))
                                    .is_some_and(|course| p.grants(course, me, right)),
                                None => p
                                    .facts
                                    .accounts
                                    .get(&AccountId(c.account_id))
                                    .is_some_and(|a| p.grants(a, me, right)),
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .await?;
                self.permissions.insert(name, Val::Text(granted));
            }
        }
        Ok(())
    }
}
