//! The part of `routes::lti::ims_services` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/ims_services.rs.

use std::sync::{Arc, OnceLock};
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::id::GlobalId;
use canvas_db::PgPool;
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Value, json};

use super::crypto;
use super::crypto::RedisClient;
use crate::api::{ApiError, Encoding, Fallback, Params};
use crate::ctx::Clock;
use crate::AppState;

/// Headers or a response Rails already rendered before an exception.
pub enum Rendered {
    Link(String),
    NotFound,
    ProgressForbidden,
}

/// Request context for LTI service routes (`skip_before_action :load_user, :require_user, :verify_authenticity_token`).
#[allow(dead_code)]
pub struct ServiceCall {
    pub rendered: Arc<OnceLock<Rendered>>,
    pub app: AppState,
    pub pool: PgPool,
    pub clock: Clock,
    pub enc: Encoding,
    pub method: String,
    pub path: String,
    pub query: String,
    pub scheme: String,
    pub host_with_port: String,
    pub host: String,
    pub origin: String,
    pub full_url: String,
    pub authorization: Option<String>,
    pub confirm_url: Option<String>,
    pub content_type: Option<String>,
    pub raw_body: Vec<u8>,
    pub params: Params,
    pub domain_root_account_id: Option<i64>,
    /// `RequestContextGenerator.request_id` (the page view slot's id)
    pub request_id: Option<String>,
    /// The request's `meta_headers`, for an ErrorReport
    pub request_context: Option<crate::request_context::RequestContext>,
}

impl ServiceCall {
    pub fn json(&self, status: StatusCode, value: Value) -> Response {
        self.enc.render(status, value)
    }

    pub fn json_ct(&self, status: StatusCode, value: Value, content_type: &'static str) -> Response {
        let mut res = (status, self.enc.encode(value)).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        res
    }

    pub fn error(&self, e: ApiError) -> Response {
        e.render(self.enc)
    }

    pub fn bearer_token(&self) -> Option<&str> {
        self.authorization
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .or_else(|| self.params.get("access_token"))
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    pub fn now_naive(&self) -> NaiveDateTime {
        self.clock.now_naive()
    }

    pub async fn default_shard(&self) -> Result<i64, Fallback> {
        Ok(canvas_db::default_shard_id(&self.pool).await?)
    }

    pub fn local_id(&self, raw: &str, shard: i64) -> Result<i64, Fallback> {
        let id = GlobalId(crate::api::find::find_id(raw)?.unwrap_or_default());
        Ok(if id.shard() == 0 || id.shard() == shard { id.local() } else { id.0 })
    }
}

pub fn with_no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

/// Parse `ToolProxy#raw_data` (Psych YAML or JSON) into `serde_json::Value`.
pub fn parse_raw_data(raw: &str) -> Result<Value, Fallback> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str(trimmed) {
        return Ok(v);
    }
    crate::api::raised::yaml_as_json(&crate::api::raised::yaml(trimmed)?)
}

/// `Lti::VariableExpander.expansion_keys`: the capabilities after the 11
/// fixed ones `DEFAULT_CAPABILITIES` starts with.
pub fn expansion_keys() -> Vec<String> {
    default_tcp_capabilities().split_off(11)
}

/// `Lti::ToolConsumerProfile::DEFAULT_CAPABILITIES`
pub fn default_tcp_capabilities() -> Vec<String> {
    vec![
        "basic-lti-launch-request",
        "ToolProxyRegistrationRequest",
        "Canvas.placements.accountNavigation",
        "Canvas.placements.courseNavigation",
        "Canvas.placements.assignmentEdit",
        "Canvas.placements.assignmentSelection",
        "Canvas.placements.assignmentView",
        "Canvas.placements.linkSelection",
        "Canvas.placements.postGrades",
        "Security.splitSecret",
        "Context.sourcedId",
        "ResourceLink.id",
        "ResourceLink.description",
        "ResourceLink.title",
        "ResourceLink.available.startDateTime",
        "ResourceLink.available.endDateTime",
        "ResourceLink.submission.endDateTime",
        "com.instructure.User.observees",
        "com.instructure.User.sectionNames",
        "com.instructure.RCS.app_host",
        "com.instructure.User.student_view",
        "com.instructure.RCS.service_jwt",
        "com.instructure.instui_nav",
        "com.instructure.Observee.sisIds",
        "Context.title",
        "com.instructure.Editor.contents",
        "com.instructure.Editor.selection",
        "com.instructure.PostMessageToken",
        "com.instructure.Assignment.lti.id",
        "com.instructure.Assignment.description",
        "com.instructure.Assignment.allowedFileExtensions",
        "com.instructure.OriginalityReport.id",
        "com.instructure.Submission.id",
        "com.instructure.File.id",
        "CourseOffering.sourcedId",
        "Context.id",
        "com.instructure.Context.globalId",
        "com.instructure.Context.uuid",
        "Context.sourcedId",
        "Context.id.history",
        "Activity.id.history",
        "Message.documentTarget",
        "Message.locale",
        "ToolConsumerInstance.guid",
        "Canvas.api.domain",
        "Canvas.api.collaborationMembers.url",
        "Canvas.api.baseUrl",
        "ToolProxyBinding.memberships.url",
        "Canvas.account.id",
        "Canvas.account.name",
        "Canvas.account.sisSourceId",
        "Canvas.account.horizonMode",
        "Canvas.rootAccount.id",
        "Canvas.rootAccount.sisSourceId",
        "com.instructure.Account.instructureIdentityOrganizationId",
        "Canvas.externalTool.global_id",
        "Canvas.externalTool.url",
        "com.instructure.brandConfigJSON.url",
        "com.instructure.brandConfigJSON",
        "com.instructure.brandConfigJS.url",
        "Canvas.css.common",
        "Canvas.shard.id",
        "Canvas.root_account.global_id",
        "Canvas.root_account.id",
        "vnd.Canvas.root_account.uuid",
        "Canvas.root_account.sisSourceId",
        "Canvas.course.id",
        "vnd.instructure.Course.uuid",
        "Canvas.course.name",
        "Canvas.course.sisSourceId",
        "com.instructure.Course.integrationId",
        "Canvas.course.startAt",
        "Canvas.course.endAt",
        "Canvas.course.workflowState",
        "Canvas.course.hideDistributionGraphs",
        "Canvas.course.gradePassbackSetting",
        "Canvas.course.horizonMode",
        "Canvas.term.startAt",
        "Canvas.term.endAt",
        "Canvas.term.name",
        "Canvas.term.id",
        "CourseSection.sourcedId",
        "Canvas.enrollment.enrollmentState",
        "com.instructure.Assignment.anonymous_grading",
        "com.instructure.Assignment.restrict_quantitative_data",
        "com.instructure.Course.gradingScheme",
        "com.Instructure.membership.roles",
        "Canvas.membership.roles",
        "Canvas.membership.concludedRoles",
        "Canvas.membership.permissions<>",
        "Canvas.course.previousContextIds",
        "Canvas.course.previousContextIds.recursive",
        "Canvas.course.previousCourseIds",
        "com.instructure.Course.rce_studio_embed_improvements",
        "Person.name.full",
        "Person.name.display",
        "Person.name.family",
        "Person.name.given",
        "com.instructure.Person.name_sortable",
        "Person.email.primary",
        "com.instructure.Person.pronouns",
        "vnd.Canvas.Person.email.sis",
        "Person.address.timezone",
        "User.image",
        "User.id",
        "Canvas.user.id",
        "vnd.instructure.User.uuid",
        "vnd.instructure.User.current_uuid",
        "com.instructure.User.instructureIdentityGlobalUserId",
        "com.instructure.User.instructureIdentityOrganizationUserId",
        "Canvas.user.prefersHighContrast",
        "Canvas.user.prefersDyslexicFont",
        "com.instructure.Course.groupIds",
        "Canvas.group.contextIds",
        "Membership.role",
        "Canvas.xuser.allRoles",
        "com.instructure.User.allRoles",
        "Canvas.user.globalId",
        "Canvas.user.isRootAccountAdmin",
        "Canvas.user.adminableAccounts",
        "User.username",
        "Canvas.user.loginId",
        "Canvas.user.sisSourceId",
        "Canvas.user.sisIntegrationId",
        "Person.sourcedId",
        "Canvas.logoutService.url",
        "Canvas.masqueradingUser.id",
        "Canvas.masqueradingUser.userId",
        "Canvas.xapi.url",
        "Caliper.url",
        "Canvas.course.sectionIds",
        "Canvas.course.sectionRestricted",
        "Canvas.course.sectionSisSourceIds",
        "com.instructure.contextLabel",
        "Canvas.module.id",
        "Canvas.moduleItem.id",
        "Canvas.assignment.id",
        "Canvas.assignment.new_quizzes_type",
        "Canvas.assignment.anonymous_participants",
        "Canvas.assignment.description",
        "CourseGroup.id",
        "com.instructure.Group.id",
        "com.instructure.Group.name",
        "com.instructure.Tag.id",
        "com.instructure.Tag.name",
        "Canvas.assignment.title",
        "Canvas.assignment.pointsPossible",
        "Canvas.assignment.hideInGradebook",
        "Canvas.assignment.omitFromFinalGrade",
        "Canvas.assignment.unlockAt",
        "Canvas.assignment.lockAt",
        "Canvas.assignment.dueAt",
        "Canvas.assignment.unlockAt.iso8601",
        "Canvas.assignment.lockAt.iso8601",
        "Canvas.assignment.dueAt.iso8601",
        "Canvas.assignment.earliestEnrollmentDueAt.iso8601",
        "Canvas.assignment.allDueAts.iso8601",
        "Canvas.assignment.published",
        "Canvas.assignment.lockdownEnabled",
        "Canvas.assignment.allowedAttempts",
        "Canvas.assignment.submission.studentAttempts",
        "LtiLink.custom.url",
        "ToolProxyBinding.custom.url",
        "ToolProxy.custom.url",
        "ToolConsumerProfile.url",
        "vnd.Canvas.OriginalityReport.url",
        "vnd.Canvas.submission.url",
        "vnd.Canvas.submission.history.url",
        "Canvas.file.media.id",
        "Canvas.file.media.type",
        "Canvas.file.media.duration",
        "Canvas.file.media.size",
        "Canvas.file.media.title",
        "Canvas.file.usageRights.name",
        "Canvas.file.usageRights.url",
        "Canvas.file.usageRights.copyrightText",
        "com.instructure.Course.accept_canvas_resource_types",
        "com.instructure.Course.canvas_resource_type",
        "com.instructure.Course.canvas_resource_id",
        "com.instructure.Course.allow_canvas_resource_selection",
        "com.instructure.Course.available_canvas_resources",
        "com.instructure.Account.usage_metrics_enabled",
        "com.instructure.user.lti_1_1_id.history",
        "LineItem.resultValue.max",
        "Canvas.account.decimal_separator",
        "Canvas.account.thousand_separator",
        "Canvas.course.aiQuizGeneration",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Check and store a nonce in Redis byte-compatibly with Rails' `Lti::Security.check_and_store_nonce`.
/// Uses Rails' `ActiveSupport::Cache::RedisCacheStore` key (`rails80:{cache_key}` on the default shard)
/// and Marshal 4.8 entry value so Rails and Rust share the exact same nonce store.
/// If Redis is unavailable or errors, the cache write did not succeed.
pub fn check_and_store_nonce_redis(cache_key: &str, timestamp: i64, nonce_age: i64, now_secs: i64) -> Result<bool, Fallback> {
    let allowed_future_skew = 60;
    if timestamp <= now_secs - nonce_age || timestamp > now_secs + allowed_future_skew {
        return Ok(false);
    }
    let Some(mut r) = RedisClient::connect() else { return Ok(false) };
    let key = format!("rails80:{cache_key}");
    let ttl = (nonce_age + allowed_future_skew).max(1);
    let val = crypto::encode_rails_cache_ok_entry((now_secs + ttl) as f64);
    Ok(r.set_nx_ex(&key, &val, ttl).unwrap_or(false))
}

/// The request line and headers, for the ErrorReport a raise writes.
pub fn parts_snapshot(req: &Request) -> Parts {
    let mut b = Request::builder().method(req.method().clone()).uri(req.uri().clone()).version(req.version());
    if let Some(h) = b.headers_mut() {
        *h = req.headers().clone();
    }
    let (mut parts, ()) = b.body(()).expect("request parts").into_parts();
    if let Some(ci) = req.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
        parts.extensions.insert(*ci);
    }
    parts
}
