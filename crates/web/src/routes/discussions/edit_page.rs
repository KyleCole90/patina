//! Course HTML editor shells for `DiscussionTopicsController#new` and `#edit`
//! (`GET /courses/:course_id/discussion_topics/new`,
//!  `GET /courses/:course_id/discussion_topics/:id/edit`).

use axum::http::header;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as penv, BlueprintStatus};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::discussion::{ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use canvas_serializers::View;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use super::{jwt_encryption_key, parse_local_id};
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json,
    insert_conditional_release_js_env, section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, LoadOpts, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const EDIT_EXTRA_RIGHTS: &[&'static str] = &[
    "read",
    "read_forum",
    "read_announcements",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "create_announcement",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_grades",
    "manage_grading_schemes",
    "set_grading_scheme",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_groups_add",
    "participate_as_student",
    "edit_discussion_anonymity",
    "edit_discussion_options",
    "edit_discussion_views",
];

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `AbstractAssignment.secure_params`: HS256 JWT with `{ "lti_assignment_id": "<uuid>" }`.
/// `AssignmentUtil.name_length_required_for_account?`, `.assignment_max_name_length` and
/// `.due_date_required_for_account?` for the context's account.
pub(crate) struct SisAssignmentSettings {
    name_length_required: bool,
    max_name_length: i64,
    due_date_required: bool,
}

impl SisAssignmentSettings {
    /// `chain` is root-first, ending at `Context.get_account(@context)`.
    pub(crate) fn load(new_sis_integrations: bool, chain: &[penv::AccountSettingRow]) -> Self {
        let syncing = account_inherited_bool(chain, "sis_syncing", false);
        SisAssignmentSettings {
            name_length_required: syncing
                && account_inherited_bool(chain, "sis_assignment_name_length", false)
                && new_sis_integrations,
            max_name_length: account_inherited_i64(chain, "sis_assignment_name_length_input"),
            due_date_required: syncing
                && account_inherited_bool(chain, "sis_require_assignment_due_date", false)
                && new_sis_integrations,
        }
    }

    pub(crate) fn insert(&self, env: &mut Map<String, Value>) {
        env.insert("MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(), json!(self.name_length_required));
        env.insert("MAX_NAME_LENGTH".into(), json!(self.max_name_length));
        env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(self.due_date_required));
    }
}

/// `Account::Settings` inherited integer setting (`.to_i` of `[:value]`, 0 when unset).
fn account_inherited_i64(chain: &[penv::AccountSettingRow], key: &str) -> i64 {
    use canvas_core::yaml::Value as Y;
    let mut value = 0;
    for acc in chain {
        let Some(raw) = acc.settings.as_deref() else { continue };
        let Ok(doc) = canvas_core::yaml::decode(raw) else { continue };
        let Some(v) = doc.get(key) else { continue };
        let (val, locked) = match v {
            Y::Hash(_) | Y::HashWithIndifferentAccess(_) => {
                (v.get("value").cloned(), matches!(v.get("locked"), Some(Y::Bool(true))))
            }
            Y::Nil => continue,
            other => (Some(other.clone()), false),
        };
        let parsed = match val {
            Some(Y::Int(n)) => n,
            Some(Y::Str(s)) => s.trim().parse().unwrap_or(0),
            _ => 0,
        };
        value = parsed;
        if locked {
            break;
        }
    }
    value
}

pub(crate) fn assignment_secure_params_jwt(jwt_key: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let payload_json = format!(r#"{{"lti_assignment_id":"{}"}}"#, uuid_v4());
    let payload = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    let signing_input = format!("{header}.{payload}");
    let mut mac = Hmac::<Sha256>::new_from_slice(jwt_key.as_bytes()).expect("any key");
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig}")
}

/// Shared implementation for `DiscussionTopicsController#new` (`raw_id: None`)
/// and `#edit` (`raw_id: Some(id)`).
pub(crate) async fn course_topic_edit_or_new_inner(
    mut req: Req,
    raw_course: String,
    raw_id: Option<String>,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    if let Some(id) = &raw_id {
        crate::api::format::segment(id)?;
    }
    let is_mobile_embed = req.params.get("embed") == Some("true");
    let course_id = parse_local_id(&raw_course, "course_id")?;
    let topic_id = match raw_id {
        Some(ref s) => Some(parse_local_id(s, "topic_id")?),
        None => None,
    };

    req.ctx.localized = true;
    let shell = if is_mobile_embed {
        Shell::load_allow_embed(&req).await?
    } else {
        Shell::load_k5(&req).await?
    };
    let opts = LoadOpts { k5: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, course_id, EDIT_EXTRA_RIGHTS, opts).await?;
    if !ctx.can("read") {
        return super::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            super::pages::CourseUnauthOpts {
                js_env_from_view: true,
                halted_before_action: true,
                ..Default::default()
            },
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let bp_status = penv::course_blueprint_status(pool, course_id).await?;

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let course_settings = Settings::parse(course_env.settings.as_deref());

    let is_new = topic_id.is_none();
    let existing_topic = match topic_id {
        Some(tid) => {
            let Some(t) = ddb::find_topic(pool, "Course", course_id, tid, false).await? else {
                return super::pages::course_topic_not_found(&req, &shell, ctx, &headers, false).await;
            };
            if t.root_topic_id.is_some() && t.group_category_id.is_some() {
                return Err(Fallback("discussion_topics#edit root_topic redirect"));
            }
            Some(t)
        }
        None => None,
    };

    let is_announcement = match &existing_topic {
        Some(t) => t.is_announcement(),
        None => req.params.get("is_announcement").is_some_and(|v| !v.is_empty()),
    };

    // Horizon course redirects non-announcements to modules
    if ctx.horizon_course() && !is_announcement {
        let loc = format!("{}/courses/{course_id}/modules", shell.base_url);
        return Ok(crate::redirect::found(&loc));
    }

    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id)).await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id)).await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(shell.root.id)).await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;

    // Check SIS / usage_rights / default_discussion_settings / grading_periods
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let post_to_sis = fenv.feature_enabled(&course_target, "post_grades").await?
        || ddb::course_has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let usage_rights_required = course_settings.truthy("usage_rights_required")
        || account_inherited_bool(&account_chain, "usage_rights_required", false);
    let default_disc_settings = if is_new {
        super::pages::yaml_setting_to_json(course_env.settings.as_deref(), "default_discussion_settings")
            .filter(|v| match v {
                Value::Null => false,
                Value::Object(m) => !m.is_empty(),
                Value::String(s) => !s.trim().is_empty(),
                _ => true,
            })
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    // `append_default_due_time_js_env`
    let default_due_time = crate::routes::assignments::course_inherited_string(
        course_env.settings.as_deref(),
        &account_chain,
        "default_due_time",
    )
    .filter(|t| !t.is_empty());
    let term_id = ddb::course_enrollment_term_id(pool, course_id).await?;
    let has_grading_periods = ddb::course_has_grading_periods(pool, course_id, term_id).await?;
    // `GradingPeriod.json_for(@context, @current_user)`
    let active_grading_periods = if has_grading_periods {
        let (gp_group, gp_rows) =
            canvas_db::gradebook_rows::course_grading_periods(pool, course_id, term_id.unwrap_or(0)).await?;
        let (periods, _) = crate::routes::gradebook::build_grading_periods_json(
            pool,
            &fenv,
            &shell,
            &ctx,
            gp_group.as_ref(),
            &gp_rows,
            req.ctx.clock.now_naive(),
        )
        .await?;
        Some(periods)
    } else {
        None
    };
    let sis = SisAssignmentSettings::load(
        fenv.feature_enabled(&account_target, "new_sis_integrations").await?,
        &account_chain,
    );

    // Check authorization (`:create` for new, `:update` for existing) and `visible_for?`
    let (can_action, can_attach, is_visible) = if let Some(ref topic) = existing_topic {
        if topic.is_section_specific || topic.only_visible_to_overrides {
            // Section-specific visibility check — safe for managers/admins/author
            if topic.user_id != Some(me) && !ctx.can("manage") && !ctx.can("read_as_admin") {
                return Err(Fallback("discussion_topics#edit section/override visibility"));
            }
        }
        let gscope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
            courses: vec![CourseId(course_id)],
            ..Default::default()
        };
        let mut facts = load_groups(pool, &gscope).await?;
        load_coursework(
            pool,
            &mut facts,
            &CourseworkScope {
                discussion_topics: vec![topic.id],
                assignments: topic.assignment_id.into_iter().collect(),
                ..Default::default()
            },
        )
        .await?;
        let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
        let (cu, ca) = pflags
            .settle(&fenv, |fl| {
                let p = Policy::new(&facts, fl, now);
                let dt = &facts.coursework.discussion_topics[&topic.id];
                (p.grants(dt, Some(UserId(me)), "update"), p.grants(dt, Some(UserId(me)), "attach"))
            })
            .await?;
        let vis = topic.user_id == Some(me)
            || ctx.can("manage")
            || ctx.can("read_as_admin")
            || (if topic.is_announcement() {
                ctx.can("read_announcements")
            } else {
                ctx.can("read_forum")
            } && topic.published());
        (cu, ca, vis)
    } else {
        // Unsaved new topic policy (`DiscussionTopic#set_policy` + `Announcement#set_policy`)
        let allow_student_topics = course_settings.not_false("allow_student_discussion_topics");
        let allow_student_att = course_settings.not_false("allow_student_forum_attachments");
        let can_create = if is_announcement {
            ctx.can("read_announcements") && ctx.can("moderate_forum")
        } else {
            (ctx.can("create_forum") || ctx.can("moderate_forum"))
                && (ctx.can("read_as_admin") || allow_student_topics)
        };
        let can_attach = if is_announcement {
            ctx.can("read_announcements") && ctx.can("moderate_forum")
        } else {
            ctx.can("moderate_forum") || (allow_student_att && ctx.can("post_to_forum"))
        };
        let vis = if is_announcement {
            ctx.can("read_announcements")
        } else {
            ctx.can("read_forum")
        } || ctx.can("manage")
            || ctx.can("read_as_admin");
        (can_create, can_attach, vis)
    };

    if !can_action || !is_visible {
        let env = super::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return super::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            super::pages::CourseUnauthOpts {
                env,
                instui_topnav: true,
                ..Default::default()
            },
        )
        .await;
    }

    // (read before the write below) `user_is_admin? || account_membership_allows || !visibility_limited_to_course_sections?`
    let limited = ddb::course_visibility_limited_to_sections(pool, course_id, me)
        .await?
        .ok_or(Fallback("discussion_topics#edit temporary enrollment"))?;

    // Side effect: `@context.try(:require_assignment_group) unless @topic.is_announcement`
    if !is_announcement {
        ddb::ensure_course_assignment_group(pool, course_id, course_env.root_account_id, now)
            .await?;
    }

    let vis_sec_ids = ddb::course_visible_section_ids(pool, course_id, me).await?;
    let user_has_restricted_vis = vis_sec_ids.is_some();
    let all_sections = penv::active_course_sections(pool, course_id).await?;
    let filtered_sections: Vec<_> = match &vis_sec_ids {
        None => all_sections,
        Some(allowed) => all_sections
            .into_iter()
            .filter(|s| allowed.contains(&s.id))
            .collect(),
    };

    let can_set_group = ctx.can("manage_groups_add");
    let default_disc_opts = fenv
        .feature_enabled(&root_target, "default_discussion_options")
        .await?;
    let can_create_asg = ctx.can("manage_assignments_add");
    let can_update_asg = ctx.can("manage_assignments_edit");
    let can_manage_assign_to_graded = if is_new {
        ctx.can("create_forum") && ctx.can("manage_assignments_add")
    } else {
        ctx.can("moderate_forum") && ctx.can("manage_assignments_edit")
    };
    let is_course_admin_or_unrestricted = ctx.can("manage") || ctx.can("read_as_admin") || !limited;
    let can_manage_assign_to_ungraded = if is_new {
        ctx.can("create_forum") && is_course_admin_or_unrestricted
    } else {
        ctx.can("moderate_forum") && is_course_admin_or_unrestricted
    };

    let mut hash = Map::new();
    hash.insert(
        "URL_ROOT".into(),
        json!(format!("/api/v1/courses/{course_id}/discussion_topics")),
    );
    hash.insert(
        "PERMISSIONS".into(),
        json!({
            "CAN_CREATE_ASSIGNMENT": can_create_asg,
            "CAN_UPDATE_ASSIGNMENT": can_update_asg,
            "CAN_ATTACH": can_attach,
            "CAN_MODERATE": ctx.can("moderate_forum"),
            "CAN_SET_GROUP": can_set_group,
            "CAN_EDIT_GRADES": ctx.can("manage_grades"),
            "CAN_MANAGE_CONTENT": ctx.can("manage_course_content_add"),
            "CAN_MANAGE_ASSIGN_TO_GRADED": can_manage_assign_to_graded,
            "CAN_MANAGE_ASSIGN_TO_UNGRADED": can_manage_assign_to_ungraded,
            "CAN_EDIT_DISCUSSION_ANONYMITY": !default_disc_opts || ctx.can("edit_discussion_anonymity"),
            "CAN_EDIT_DISCUSSION_OPTIONS": !default_disc_opts || ctx.can("edit_discussion_options"),
            "CAN_EDIT_DISCUSSION_VIEWS": !default_disc_opts || ctx.can("edit_discussion_views"),
        }),
    );

    let course_published = course_env.workflow_state == "available";
    let mut attrs: Map<String, Value> = if let Some(ref topic) = existing_topic {
        let drows = DiscussionRows::load(
            pool,
            &DiscussionNeed {
                course: Some(course_id),
                topics: vec![topic.id],
                viewer: Some(me),
                include_assignment: true,
                batch_mode: true,
                include_context_enrollment_feed_code: true,
                ..DiscussionNeed::default()
            },
            shell.root.id,
            now,
        )
        .await?;
        let (mut gs, cw, mut fs) = drows.policy_scopes(Some(me), shell.root.id);
        gs.accounts
            .extend([AccountId(shell.site_admin), AccountId(shell.root.id)]);
        let mut facts = if !fs.attachments.is_empty() || !fs.folders.is_empty() {
            fs.users.extend(gs.users.iter().copied());
            fs.accounts.extend(gs.accounts.iter().copied());
            fs.courses.extend(gs.courses.iter().copied());
            fs.groups.extend(gs.groups.iter().copied());
            canvas_policy::files_facts::load_files(pool, &fs).await?
        } else {
            load_groups(pool, &gs).await?
        };
        load_coursework(pool, &mut facts, &cw).await?;
        if topic.could_be_locked {
            facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
                pool,
                &[("DiscussionTopic", topic.id)],
                &[UserId(me)],
            )
            .await?;
        }
        let enc_key = req
            .ctx
            .app
            .encryption_keys.current().as_str();
        let jwt_key = jwt_encryption_key()?;
        let targs = TopicArgs {
            context: Some(ContextKind::Course(course_id)),
            user_can_moderate: Some(ctx.can("moderate_forum")),
            include_assignment: true,
            include_usage_rights: usage_rights_required,
            override_dates: false,
            batch_mode: true,
            ..TopicArgs::default()
        };
        let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
        let (mut obj, ovs_json) = pflags
            .settle(&fenv, |fl| -> Result<(Map<String, Value>, Option<Vec<Value>>), Fallback> {
                let p = Policy::new(&facts, fl, now);
                let v = View {
                    p: &p,
                    rows: &drows.base,
                    viewer: Some(me),
                    domain_root: shell.root.id,
                    origin: &shell.base_url,
                };
                let dv = DiscussionView {
                    view: &v,
                    rows: &drows,
                    encryption_key: enc_key,
                    jwt_key,
                };
                let obj = dv
                    .discussion_topic_api_json(topic.id, &targs)
                    .map_err(|e| Fallback(e.0))?;
                let ovs_json = if let Some(aid) = topic.assignment_id {
                    let mod_ids: Vec<i64> = drows
                        .assignments
                        .module_tags
                        .get(&("Assignment".to_string(), aid))
                        .map(|tags| tags.iter().map(|t| t.context_module_id).collect())
                        .unwrap_or_default();
                    let active_ovs: Vec<_> = drows
                        .assignments
                        .overrides
                        .iter()
                        .filter(|o| {
                            o.workflow_state == "active"
                                && (o.assignment_id == Some(aid)
                                    || o.context_module_id
                                        .is_some_and(|mid| mod_ids.contains(&mid)))
                        })
                        .collect();
                    if active_ovs.is_empty() {
                        Some(vec![])
                    } else if ctx.can("read_as_admin") {
                        let current_enrolled_users: std::collections::HashSet<i64> = facts
                            .coursework
                            .cw_enrollments
                            .iter()
                            .filter(|e| {
                                e.course_id == CourseId(course_id)
                                    && matches!(
                                        e.workflow_state.as_str(),
                                        "active" | "invited" | "creation_pending"
                                    )
                                    && vis_sec_ids
                                        .as_ref()
                                        .is_none_or(|secs| secs.contains(&e.course_section_id))
                            })
                            .map(|e| e.user_id.0)
                            .collect();
                        let filtered: Vec<_> = active_ovs
                            .into_iter()
                            .filter(|o| match o.set_type.as_deref() {
                                Some("CourseSection") => vis_sec_ids
                                    .as_ref()
                                    .is_none_or(|secs| o.set_id.is_some_and(|s| secs.contains(&s))),
                                Some("Group" | "Noop" | "Course") => true,
                                Some("ADHOC") => drows
                                    .assignments
                                    .override_students
                                    .get(&o.id)
                                    .is_some_and(|us| {
                                        us.iter().any(|u| current_enrolled_users.contains(u))
                                    }),
                                _ => false,
                            })
                            .collect();
                        let av = AssignmentView {
                            view: &v,
                            rows: &drows.assignments,
                            encryption_key: enc_key,
                            jwt_key,
                        };
                        Some(
                            av.assignment_overrides_json(&filtered)
                                .map_err(|e| Fallback(e.0))?,
                        )
                    } else {
                        return Err(Fallback("discussion_topics#edit assignment_overrides non-admin"));
                    }
                } else {
                    None
                };
                Ok((obj, ovs_json))
            })
            .await??;

        let has_threaded = ddb::topic_has_threaded_replies(pool, topic.id).await?;
        obj.insert("has_threaded_replies".into(), json!(has_threaded));

        if let Some(aid) = topic.assignment_id {
            let has_subs = ddb::assignment_has_student_submissions(pool, aid).await?;
            if let Some(asg_obj) = obj.get_mut("assignment").and_then(Value::as_object_mut) {
                asg_obj.insert(
                    "assignment_overrides".into(),
                    Value::Array(ovs_json.unwrap_or_default()),
                );
                asg_obj.insert("has_student_submissions".into(), json!(has_subs));
            }
        }
        obj
    } else {
        Map::new()
    };

    let can_group = if is_announcement {
        false
    } else {
        match &existing_topic {
            Some(t) => ddb::topic_can_unpublish(pool, course_id, t.id, t.assignment_id, t.root_topic()).await?,
            None => true,
        }
    };
    attrs.insert("is_announcement".into(), json!(is_announcement));
    attrs.insert("can_group".into(), json!(can_group));
    attrs.insert("course_published".into(), json!(course_published));

    // `handle_assignment_edit_params(hash[:ATTRIBUTES])`
    if let Some(title) = req.params.get("title") {
        attrs.insert("title".into(), json!(title));
    }
    let p_due = req.params.get("due_at");
    let p_pts = req.params.get("points_possible");
    let p_ag = req.params.get("assignment_group_id");
    if p_due.is_some() || p_pts.is_some() || p_ag.is_some() {
        if !attrs.contains_key("assignment") && can_create_asg {
            attrs.insert("assignment".into(), Value::Object(Map::new()));
        }
        if let Some(asg_obj) = attrs.get_mut("assignment").and_then(Value::as_object_mut) {
            if let Some(d) = p_due {
                let val = if d.is_empty() || d == "null" {
                    Value::Null
                } else {
                    json!(d)
                };
                asg_obj.insert("due_at".into(), val);
            }
            if let Some(pts) = p_pts {
                asg_obj.insert("points_possible".into(), json!(pts));
            }
            if let Some(ag) = p_ag {
                asg_obj.insert("assignment_group_id".into(), json!(ag));
            }
        }
    }
    hash.insert("ATTRIBUTES".into(), Value::Object(attrs));

    let is_anonymous = existing_topic.as_ref().is_some_and(|t| t.anonymous());
    let group_categories: Vec<Value> = if can_set_group && !is_anonymous {
        let extra_gc = existing_topic.as_ref().and_then(|t| t.group_category_id);
        ddb::course_group_categories_for_edit(pool, course_id, extra_gc)
            .await?
            .into_iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect()
    } else {
        vec![]
    };

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_edit")
        || ctx.can("manage_tags_delete");
    let lock_all_ann = course_settings.truthy("lock_all_announcements")
        || account_inherited_bool(&account_chain, "lock_all_announcements", false);
    let homeroom = ctx.elementary_homeroom();
    let is_module_item = match &existing_topic {
        Some(t) => ddb::has_context_module_tag(pool, t.id, t.assignment_id).await?,
        None => false,
    };

    let react_disc_post = fenv
        .feature_enabled(&course_target, "react_discussions_post")
        .await?;
    let grading_scheme_updates = fenv
        .feature_enabled(&site_admin_target, "grading_scheme_updates")
        .await?;
    let archived_grading_schemes = fenv
        .feature_enabled(&site_admin_target, "archived_grading_schemes")
        .await?;
    let disc_checkpoints = fenv
        .feature_enabled(&account_target, "discussion_checkpoints")
        .await?;
    let asg_edit_not_on_ann = fenv
        .feature_enabled(&site_admin_target, "assignment_edit_placement_not_on_announcements")
        .await?;

    let sis_name = account_chain
        .first()
        .and_then(|a| a.settings.as_deref())
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .and_then(|v| v.get("sis_name").and_then(|x| x.as_str()).map(str::to_string))
        .unwrap_or_else(|| "SIS".to_string());

    let query_suffix = req
        .fullpath
        .split_once('?')
        .map(|(_, q)| format!("?{q}"))
        .unwrap_or_default();
    let cancel_to = if let Some(ref t) = existing_topic {
        if t.is_announcement() {
            format!("{}/courses/{course_id}/announcements/{}{query_suffix}", shell.base_url, t.id)
        } else {
            format!("{}/courses/{course_id}/discussion_topics/{}{query_suffix}", shell.base_url, t.id)
        }
    } else if is_announcement {
        format!("{}/courses/{course_id}/announcements{query_suffix}", shell.base_url)
    } else {
        format!("{}/courses/{course_id}/discussion_topics{query_suffix}", shell.base_url)
    };

    let mut env = Map::new();
    let domain = shell
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&shell.base_url);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain,
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    let asg_id = existing_topic.as_ref().and_then(|t| t.assignment_id);
    env.insert("ASSIGNMENT_ID".into(), json!(asg_id));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("discussion_topic"));
    env.insert("CONTEXT_ID".into(), json!(course_id));
    env.insert("GROUP_CONTEXT_TYPE".into(), Value::Null);
    env.insert("DISCUSSION_TOPIC".into(), Value::Object(hash));
    env.insert("GROUP_CATEGORIES".into(), Value::Array(group_categories));
    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert("CAN_MANAGE_DIFFERENTIATION_TAGS".into(), json!(can_manage_tags));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));
    env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(lock_all_ann || homeroom));
    env.insert(
        "CREATE_ANNOUNCEMENTS_UNLOCKED".into(),
        json!(shell.prefs.truthy("create_announcements_unlocked")),
    );
    env.insert("USAGE_RIGHTS_REQUIRED".into(), json!(usage_rights_required));
    env.insert("IS_MODULE_ITEM".into(), json!(is_module_item));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_files": ctx.can("manage_files_add") || ctx.can("manage_files_edit") || ctx.can("manage_files_delete"),
            "manage_grading_schemes": ctx.can("manage_grading_schemes"),
            "set_grading_scheme": ctx.can("set_grading_scheme"),
        }),
    );
    env.insert("REACT_DISCUSSIONS_POST".into(), json!(react_disc_post));
    env.insert(
        "allow_student_anonymous_discussion_topics".into(),
        json!(course_settings.truthy("allow_student_anonymous_discussion_topics")),
    );
    env.insert("context_is_not_group".into(), json!(true));
    env.insert("GRADING_SCHEME_UPDATES_ENABLED".into(), json!(grading_scheme_updates));
    env.insert("ARCHIVED_GRADING_SCHEMES_ENABLED".into(), json!(archived_grading_schemes));
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert(
        "ASSIGNMENT_EDIT_PLACEMENT_NOT_ON_ANNOUNCEMENTS".into(),
        json!(asg_edit_not_on_ann),
    );
    env.insert("ANNOUNCEMENTS_COMMENTS_DISABLED".into(), json!(lock_all_ann));
    let mut discussion_content_locked = false;
    let mut master_course_data: Option<Map<String, Value>> = None;
    if let Some(ref topic) = existing_topic {
        match bp_status {
            BlueprintStatus::Master => {
                if let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? {
                    let raw = ddb::master_content_tag_restrictions_by_content(
                        pool,
                        tpl.id,
                        "DiscussionTopic",
                        &[topic.id],
                    )
                    .await?
                    .into_iter()
                    .next()
                    .and_then(|(_, r)| r);
                    let restrictions = parse_mc_restrictions(raw.as_deref());
                    let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
                    let mut m = Map::new();
                    m.insert("is_master_course_master_content".into(), json!(true));
                    m.insert("restricted_by_master_course".into(), json!(is_restricted));
                    if is_restricted {
                        m.insert(
                            "master_course_restrictions".into(),
                            Value::Object(restrictions),
                        );
                    }
                    let defaults = default_restrictions_for_type(&tpl, "DiscussionTopic");
                    m.insert("default_restrictions".into(), Value::Object(defaults));
                    master_course_data = Some(m);
                }
            }
            BlueprintStatus::Child => {
                let mig_id = ddb::topic_migration_ids(pool, &[topic.id])
                    .await?
                    .into_iter()
                    .next()
                    .and_then(|(_, m)| m);
                if let Some(mid) = mig_id.filter(|s| s.starts_with("mc_")) {
                    let raw = ddb::child_content_restrictions_by_migration_ids(pool, &[mid])
                        .await?
                        .into_iter()
                        .next()
                        .and_then(|(_, r)| r);
                    let restrictions = parse_mc_restrictions(raw.as_deref());
                    let all_locked = restrictions.get("all").and_then(Value::as_bool) == Some(true);
                    discussion_content_locked = all_locked
                        || restrictions.get("content").and_then(Value::as_bool) == Some(true);
                    let is_restricted = all_locked
                        || ["content", "settings", "state", "availability_dates"]
                            .iter()
                            .any(|k| restrictions.get(*k).and_then(Value::as_bool) == Some(true));
                    let mut m = Map::new();
                    m.insert("is_master_course_child_content".into(), json!(true));
                    m.insert("restricted_by_master_course".into(), json!(is_restricted));
                    if is_restricted {
                        m.insert(
                            "master_course_restrictions".into(),
                            Value::Object(restrictions),
                        );
                    }
                    master_course_data = Some(m);
                } else {
                    master_course_data = Some(Map::new());
                }
            }
            BlueprintStatus::None => {}
        }
    }

    env.insert("DISCUSSION_DEFAULT_EXPAND_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_DEFAULT_SORT_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_CONTENT_LOCKED".into(), json!(discussion_content_locked));
    env.insert("DEFAULT_DISCUSSION_SETTINGS".into(), default_disc_settings);
    env.insert("SECTION_LIST".into(), section_list_json(&filtered_sections, true));
    env.insert("USER_HAS_RESTRICTED_VISIBILITY".into(), json!(user_has_restricted_vis));
    if let Some(ref topic) = existing_topic {
        if topic.is_section_specific {
            let sel_ids = ddb::topic_section_visibility_ids(pool, topic.id).await?;
            let sel: Vec<Value> = filtered_sections
                .iter()
                .filter(|s| sel_ids.contains(&s.id))
                .map(|s| json!({ "id": s.id, "name": s.name }))
                .collect();
            env.insert("SELECTED_SECTION_LIST".into(), Value::Array(sel));
        }
    }
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    if post_to_sis && is_new {
        let post_to_sis_default =
            account_inherited_bool(&account_chain, "sis_default_grade_export", false);
        env.insert("POST_TO_SIS_DEFAULT".into(), json!(post_to_sis_default));
    }
    env.insert(
        "STUDENT_PLANNER_ENABLED".into(),
        json!(
            ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")
        ),
    );
    env.insert("SECTION_SPECIFIC_DISCUSSIONS_ENABLED".into(), json!(true));
    sis.insert(&mut env);
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("CANCEL_TO".into(), json!(cancel_to));
    if let Some(periods) = active_grading_periods {
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }
    env.insert("allow_self_signup".into(), json!(true));
    env.insert("group_user_type".into(), json!("student"));
    if let Some(due_time) = default_due_time {
        env.insert("DEFAULT_DUE_TIME".into(), json!(due_time));
    }
    env.insert("COURSE_ID".into(), json!(course_id));
    if grading_scheme_updates {
        let gsid = ddb::course_default_grading_standard_id(
            pool,
            course_id,
            course_env.account_id,
            course_env.workflow_state == "completed",
        )
        .await?;
        env.insert("COURSE_DEFAULT_GRADING_SCHEME_ID".into(), json!(gsid));
    }
    let restrict_qd = course_env
        .settings
        .as_deref()
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .and_then(|v| v.get("restrict_quantitative_data").cloned());
    env.insert(
        "RESTRICT_QUANTITATIVE_DATA".into(),
        match restrict_qd {
            Some(canvas_core::yaml::Value::Bool(b)) => json!(b),
            _ => Value::Null,
        },
    );
    env.insert("context_id".into(), json!(course_id));
    env.insert("context_type".into(), json!("Course"));
    if is_new || asg_id.is_none() {
        let jwt_key = jwt_encryption_key()?;
        env.insert(
            "ASSIGNMENT_SECURE_PARAMS".into(),
            json!(assignment_secure_params_jwt(jwt_key)),
        );
    }

    if let Some(mc_data) = master_course_data {
        env.insert("MASTER_COURSE_DATA".into(), Value::Object(mc_data));
    }

    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            include_active_rules: false,
            can_read_or_manage_assignments: false,
        },
    )
    .await?;
    // `ConditionalRelease::Service.env_for(context, user, assignment: @topic.assignment)`:
    // the assignment's attributes lead the env when it isn't locked for the editor
    if let (Some(aid), Some(Value::Object(cyoe))) = (asg_id, env.get("CONDITIONAL_RELEASE_ENV").cloned()) {
        if !ctx.can("read_as_admin") {
            return Err(Fallback("discussion_topics#edit conditional release assignment"));
        }
        let a = ddb::cr_assignment_attributes_row(pool, aid)
            .await?
            .ok_or(Fallback("discussion_topics#edit conditional release assignment"))?;
        // `grading_scheme` of a custom grading standard isn't ported
        if a.grading_standard_id.is_some()
            || ddb::course_grading_standard_id(pool, course_id).await?.is_some()
            || canvas_db::assignments_store::account_chain_has_default_grading_standard(pool, &account_ids).await?
        {
            return Err(Fallback("discussion_topics#edit conditional release assignment"));
        }
        let mut m = Map::new();
        m.insert(
            "assignment".into(),
            json!({
                "id": aid,
                "title": a.title,
                "description": a.description,
                "points_possible": a.points_possible,
                "grading_type": a.grading_type,
                "submission_types": a.submission_types,
                "grading_scheme": DEFAULT_GRADING_SCHEME
                    .iter()
                    .map(|(label, bound)| ((*label).to_string(), json!(bound)))
                    .collect::<Map<String, Value>>(),
            }),
        );
        m.extend(cyoe);
        env.insert("CONDITIONAL_RELEASE_ENV".into(), Value::Object(m));
    }

    let l = shell.locale.as_str();
    let (active_tab, crumbs) = if let Some(ref topic) = existing_topic {
        let sec = if topic.is_announcement() {
            Crumb::link(
                crate::i18n::t(l, "crumbs.announcements", "Announcements", &[]),
                format!("/courses/{course_id}/announcements"),
            )
        } else {
            Crumb::link(
                crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                format!("/courses/{course_id}/discussion_topics"),
            )
        };
        let topic_crumb = Crumb::link(
            topic.title.clone().unwrap_or_default(),
            format!("/courses/{course_id}/discussion_topics/{}", topic.id),
        );
        (
            if topic.is_announcement() {
                "announcements"
            } else {
                "discussions"
            },
            vec![
                sec,
                topic_crumb,
                Crumb::text(crate::i18n::t(l, "discussion_topics.edit_crumb", "Edit", &[])),
            ],
        )
    } else {
        // `#new` sets no active tab (`add_discussion_or_announcement_crumb` only runs on edit)
        ("", vec![])
    };

    let page_title = match (is_announcement, is_new) {
        (true, true) => crate::i18n::t(l, "title.new_announcement", "New Announcement", &[]),
        (true, false) => crate::i18n::t(l, "title.edit_announcement", "Edit Announcement", &[]),
        (false, true) => crate::i18n::t(l, "title.new_topic", "New Discussion Topic", &[]),
        (false, false) => crate::i18n::t(l, "title.edit_topic", "Edit Discussion Topic", &[]),
    };

    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(page_title),
            js_bundles: vec!["discussion_topic_edit_v2"],
            css_bundles: vec![
                "discussions_index",
                "learning_outcomes",
                "conditional_release_editor",
            ],
            mobile_embed: is_mobile_embed,
            env,
            // `ungraded_discussion_overrides` are models, not hashes, when `js_env` stringifies
            raw_env_keys: vec!["DISCUSSION_TOPIC.ATTRIBUTES.ungraded_discussion_overrides"],
            crumbs,
            active_tab: (!active_tab.is_empty()).then_some(active_tab.into()),
            context_in_env: true,
            instui_topnav: true,
            content: String::new(),
            ..Page::default()
        },
    );
    page::render(&req, &shell, page).await
}

/// `GradingStandard.default_grading_standard` (`Canvas::Plugin` default scheme).
const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

pub(crate) fn parse_mc_restrictions(raw: Option<&str>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return out;
    };
    let entries = match canvas_core::yaml::decode(raw) {
        Ok(
            canvas_core::yaml::Value::Hash(e)
            | canvas_core::yaml::Value::HashWithIndifferentAccess(e),
        ) => e,
        _ => return out,
    };
    for (k, v) in entries {
        let key = match k {
            canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
            _ => continue,
        };
        let val = match v {
            canvas_core::yaml::Value::Bool(b) => Value::Bool(b),
            canvas_core::yaml::Value::Nil => Value::Null,
            canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => {
                Value::String(s)
            }
            canvas_core::yaml::Value::Int(i) => json!(i),
            _ => continue,
        };
        out.insert(key, val);
    }
    out
}

pub(crate) fn default_restrictions_for_type(
    tpl: &ddb::MasterTemplateRow,
    class_name: &str,
) -> Map<String, Value> {
    if tpl.use_default_restrictions_by_type {
        let Some(raw) = tpl
            .default_restrictions_by_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return Map::new();
        };
        let entries = match canvas_core::yaml::decode(raw) {
            Ok(
                canvas_core::yaml::Value::Hash(e)
                | canvas_core::yaml::Value::HashWithIndifferentAccess(e),
            ) => e,
            _ => return Map::new(),
        };
        for (k, v) in entries {
            let key = match k {
                canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
                _ => continue,
            };
            if key == class_name {
                if let canvas_core::yaml::Value::Hash(inner)
                | canvas_core::yaml::Value::HashWithIndifferentAccess(inner) = v
                {
                    let mut out = Map::new();
                    for (ik, iv) in inner {
                        let ikey = match ik {
                            canvas_core::yaml::Value::Str(s)
                            | canvas_core::yaml::Value::Symbol(s) => s,
                            _ => continue,
                        };
                        if let canvas_core::yaml::Value::Bool(b) = iv {
                            out.insert(ikey, Value::Bool(b));
                        }
                    }
                    return out;
                }
            }
        }
        Map::new()
    } else {
        parse_mc_restrictions(tpl.default_restrictions.as_deref())
    }
}
