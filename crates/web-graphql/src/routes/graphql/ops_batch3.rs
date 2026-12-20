//! Batch 3 high-frequency GraphQL operations:
//! 26. `SpeedGraderLegacy_CommentBankItemsCount` (63 reqs, speedgrader)
//! 27. `SpeedGrader_LtiAssetProcessorsQuery` (62 reqs, speedgrader)
//! 28. `SpeedGrader_LtiAssetReportsQuery` (62 reqs, speedgrader)
//! 29. `GetModulesStudentQuery` (57 reqs, modules)

use super::variables::required_variable;
use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_db::graphql_rows as gdb;
use canvas_db::modules_rows as mdb;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_cursor, encode_relay_id, iso8601,
    opt_iso8601, paginate_connection, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};

// ============================================================================
// Canonical query documents
// ============================================================================

const DOC_COMMENT_BANK_COUNT_PLAIN: &str = r#"
  query SpeedGraderLegacy_CommentBankItemsCount($userId: ID!) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        commentBankItemsConnection {
          pageInfo {
            totalCount
          }
        }
      }
    }
  }
"#;

const DOC_COMMENT_BANK_COUNT_APOLLO: &str = r#"
  query SpeedGraderLegacy_CommentBankItemsCount($userId: ID!) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        commentBankItemsConnection {
          pageInfo {
            totalCount
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_LTI_ASSET_PROCESSORS_PLAIN: &str = r#"
  query SpeedGrader_LtiAssetProcessorsQuery($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      ltiAssetProcessorsConnection {
        nodes { ...LtiAssetProcessorFragment }
      }
    }
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
    }
  }
"#;

const DOC_LTI_ASSET_PROCESSORS_APOLLO: &str = r#"
  query SpeedGrader_LtiAssetProcessorsQuery($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      ltiAssetProcessorsConnection {
        nodes {
          ...LtiAssetProcessorFragment
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
      __typename
    }
    __typename
  }
"#;

const DOC_LTI_ASSET_REPORTS_PLAIN: &str = r#"
  query SpeedGrader_LtiAssetReportsQuery($assignmentId: ID!, $studentUserId: ID, $studentAnonymousId: ID) {
    submission(assignmentId: $assignmentId, userId: $studentUserId, anonymousId: $studentAnonymousId) {
      ltiAssetReportsConnection(first: 100) {
        nodes {
          ...LtiAssetReportCommonFields
        }
        pageInfo {
          hasNextPage
        }
      }
    }
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId,
      submissionAttempt,
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
      }
    }
  }
"#;

const DOC_LTI_ASSET_REPORTS_APOLLO: &str = r#"
  query SpeedGrader_LtiAssetReportsQuery($assignmentId: ID!, $studentUserId: ID, $studentAnonymousId: ID) {
    submission(assignmentId: $assignmentId, userId: $studentUserId, anonymousId: $studentAnonymousId) {
      ltiAssetReportsConnection(first: 100) {
        nodes {
          ...LtiAssetReportCommonFields
          __typename
        }
        pageInfo {
          hasNextPage
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId
      submissionAttempt
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
        __typename
      }
      __typename
    }
    __typename
  }
"#;

const DOC_GET_MODULES_STUDENT: &str = r#"
  query GetModulesStudentQuery($courseId: ID!, $cursor: String) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        modulesConnection(first: 100, after: $cursor) {
          edges {
            cursor
            node {
              id
              _id
              name
              position
              published
              unlockAt
              requirementCount
              requireSequentialProgress
              prerequisites {
                id
                name
                type
              }
              completionRequirements {
                id
                type
                minScore
                minPercentage
              }
              progression {
                id
                _id
                workflowState
                collapsed
                completedAt
                completed
                locked
                unlocked
                started
                currentPosition
                requirementsMet {
                  id
                  minPercentage
                  minScore
                  score
                  type
                }
                incompleteRequirements {
                  id
                  minPercentage
                  minScore
                  score
                  type
                }
              }
              submissionStatistics {
                latestDueAt
                missingAssignmentCount
              }
              moduleItemsTotalCount
            }
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
      }
    }
  }
"#;

struct Batch3Hashes {
    comment_bank_plain: String,
    comment_bank_apollo: String,
    lti_processors_plain: String,
    lti_processors_apollo: String,
    lti_reports_plain: String,
    lti_reports_apollo: String,
    get_modules_student: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Batch3Hashes {
    static H: OnceLock<Batch3Hashes> = OnceLock::new();
    H.get_or_init(|| Batch3Hashes {
        comment_bank_plain: doc_hash(DOC_COMMENT_BANK_COUNT_PLAIN),
        comment_bank_apollo: doc_hash(DOC_COMMENT_BANK_COUNT_APOLLO),
        lti_processors_plain: doc_hash(DOC_LTI_ASSET_PROCESSORS_PLAIN),
        lti_processors_apollo: doc_hash(DOC_LTI_ASSET_PROCESSORS_APOLLO),
        lti_reports_plain: doc_hash(DOC_LTI_ASSET_REPORTS_PLAIN),
        lti_reports_apollo: doc_hash(DOC_LTI_ASSET_REPORTS_APOLLO),
        get_modules_student: doc_hash(DOC_GET_MODULES_STUDENT),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    let op = req.op_name;
    if req.doc_hash == h.comment_bank_plain
        && (op.is_empty() || op == "SpeedGraderLegacy_CommentBankItemsCount")
    {
        return Some(resolver!(comment_bank_count, false));
    }
    if req.doc_hash == h.comment_bank_apollo
        && (op.is_empty() || op == "SpeedGraderLegacy_CommentBankItemsCount")
    {
        return Some(resolver!(comment_bank_count, true));
    }
    if req.doc_hash == h.lti_processors_plain
        && (op.is_empty() || op == "SpeedGrader_LtiAssetProcessorsQuery")
    {
        return Some(resolver!(lti_asset_processors, false));
    }
    if req.doc_hash == h.lti_processors_apollo
        && (op.is_empty() || op == "SpeedGrader_LtiAssetProcessorsQuery")
    {
        return Some(resolver!(lti_asset_processors, true));
    }
    if req.doc_hash == h.lti_reports_plain
        && (op.is_empty() || op == "SpeedGrader_LtiAssetReportsQuery")
    {
        return Some(resolver!(lti_asset_reports, false));
    }
    if req.doc_hash == h.lti_reports_apollo
        && (op.is_empty() || op == "SpeedGrader_LtiAssetReportsQuery")
    {
        return Some(resolver!(lti_asset_reports, true));
    }
    if req.doc_hash == h.get_modules_student
        && (op.is_empty() || op == "GetModulesStudentQuery")
    {
        return Some(resolver!(get_modules, true));
    }
    None
}

fn null_field(req: &GqlRequest, key: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(key.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 26. SpeedGraderLegacy_CommentBankItemsCount
// ============================================================================

async fn comment_bank_count(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let user_id = match super::helpers::legacy_node_id(req, &raw_id, "User").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    // `UserType#comment_bank_items_connection` is `nil` for anyone but
    // `current_user`; `GraphQLNodeLoader` decides whether the node shows.
    if user_id != req.user_id {
        return other_user_comment_bank(req, user_id, with_typename).await;
    }
    let pool = req.call.ctx.app.db.default_pool();
    let count = gdb::user_comment_bank_items_count(pool, user_id)
        .await
        .map_err(db_err)?;

    let mut pi = Map::new();
    pi.insert("totalCount".into(), json!(count));
    if with_typename {
        pi.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }
    let mut conn = Map::new();
    conn.insert("pageInfo".into(), Value::Object(pi));
    if with_typename {
        conn.insert(
            "__typename".into(),
            Value::String("CommentBankItemConnection".into()),
        );
    }
    let mut user_obj = Map::new();
    user_obj.insert("commentBankItemsConnection".into(), Value::Object(conn));
    if with_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

/// `GraphQLNodeLoader.load("User")` for another user: `nil` when the user
/// doesn't exist or isn't visible ([`super::helpers::user_node_visible`]).
async fn other_user_comment_bank(req: &GqlRequest, user_id: i64, with_typename: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    if !canvas_db::graphql_grading::user_exists(pool, user_id)
        .await
        .map_err(db_err)?
        || !super::helpers::user_node_visible(req, user_id).await?
    {
        return null_field(req, "legacyNode");
    }
    let mut user_obj = Map::new();
    user_obj.insert("commentBankItemsConnection".into(), Value::Null);
    if with_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 27. SpeedGrader_LtiAssetProcessorsQuery
// ============================================================================

async fn lti_asset_processors(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "assignmentId") else {
        return required_variable(req, "assignmentId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_id, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = gdb::find_assignment_for_lti(pool, asgn_id)
        .await
        .map_err(db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .assignments
                .get(&asgn.id)
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return null_field(req, "assignment");
    }

    let root_target = Target::account(&env, asgn.root_account_id)
        .await
        .map_err(db_err)?;
    let enabled = env
        .feature_enabled(&root_target, "lti_asset_processor")
        .await
        .unwrap_or(false);

    let conn_val = if !enabled {
        Value::Null
    } else {
        let mut nodes = super::assets::processors(req, &[asgn.id], with_typename, false).await?;
        super::assets::processor_connection(nodes.remove(&asgn.id), with_typename)
    };

    let mut a_obj = Map::new();
    a_obj.insert("ltiAssetProcessorsConnection".into(), conn_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }
    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 28. SpeedGrader_LtiAssetReportsQuery
// ============================================================================

async fn lti_asset_reports(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return required_variable(req, "assignmentId");
    };
    let raw_uid = var_id(&req.variables, "studentUserId");
    let raw_anon = var_id(&req.variables, "studentAnonymousId");
    // graphql-ruby prepares all supplied arguments before calling `QueryType#submission`
    let prepared = |raw: &str, ty: &str| super::helpers::prepared_root_id(req, raw, ty, "submission");
    let asgn_id = match prepared(&raw_aid, "Assignment") {
        Ok(t) => t.as_deref().and_then(crate::api::find::where_id),
        Err(out) => return out,
    };
    let student_user_id = match raw_uid.as_deref() {
        Some(raw) => match prepared(raw, "User") {
            Ok(t) => Some(t.as_deref().and_then(crate::api::find::where_id)),
            Err(out) => return out,
        },
        None => None,
    };

    if raw_uid.is_none() && raw_anon.is_none() {
        return super::helpers::root_field_error(
            req,
            "submission",
            "Must specify an id or an assignment_id and user_id or an assignment_id and an anonymous_id",
        );
    }

    let Some(asgn_id) = asgn_id else {
        return null_field(req, "submission");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = gdb::find_assignment_for_lti(pool, asgn_id)
        .await
        .map_err(db_err)?
    else {
        return null_field(req, "submission");
    };
    if asgn.context_type != "Course" {
        return null_field(req, "submission");
    }

    let by_user = raw_uid.is_some();
    let sub = if let Some(uid_opt) = student_user_id {
        let Some(uid) = uid_opt else {
            return null_field(req, "submission");
        };
        gdb::find_submission_for_lti(pool, asgn.id, uid)
            .await
            .map_err(db_err)?
    } else if let Some(anon) = raw_anon.as_deref() {
        gdb::find_submission_for_lti_by_anon(pool, asgn.id, anon)
            .await
            .map_err(db_err)?
    } else {
        None
    };
    let Some(sub) = sub else {
        return null_field(req, "submission");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        submissions: vec![sub.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read_sub, is_grader, can_view_all_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let s_read = facts
                .coursework
                .submissions
                .get(&sub.id)
                .is_some_and(|s| p.grants(s, u, "read"));
            let view_all = facts
                .courses
                .get(&CourseId(asgn.context_id))
                .is_some_and(|c| p.grants(c, u, "view_all_grades"));
            let g = view_all
                || facts
                    .courses
                    .get(&CourseId(asgn.context_id))
                    .is_some_and(|c| p.grants(c, u, "manage_grades"));
            (s_read, g, view_all)
        })
        .await
        .map_err(db_err)?;

    if by_user && sub.user_id != req.user_id {
        let honor_anon = if let Some(sa_id) = env.site_admin_id {
            let sa_target = Target::account(&env, sa_id).await.map_err(db_err)?;
            env.feature_enabled(&sa_target, "graphql_honor_anonymous_grading")
                .await
                .unwrap_or(false)
        } else {
            false
        };
        if honor_anon {
            let anonymize = if asgn.anonymous_grading {
                if asgn.moderated_grading {
                    asgn.grades_published_at.is_none()
                } else {
                    !canvas_db::graphql_grading::unposted_anonymous_assignment_ids(pool, &[asgn.id])
                        .await
                        .map_err(db_err)?
                        .is_empty()
                }
            } else {
                false
            };
            let nq_anon = super::helpers::anonymous_participants(asgn.settings.as_deref());
            let can_read_name = !(anonymize || nq_anon)
                && (!asgn.anonymous_peer_reviews || can_view_all_grades);
            if !can_read_name {
                return null_field(req, "submission");
            }
        }
    }

    if !can_read_sub {
        return null_field(req, "submission");
    }

    let root_target = Target::account(&env, asgn.root_account_id)
        .await
        .map_err(db_err)?;
    let enabled = env
        .feature_enabled(&root_target, "lti_asset_processor")
        .await
        .unwrap_or(false);
    let disc_blocked = sub.submission_type.as_deref() == Some("discussion_topic")
        && !env
            .feature_enabled(&root_target, "lti_asset_processor_discussions")
            .await
            .unwrap_or(false);

    let conn_val = if !enabled || disc_blocked {
        Value::Null
    } else {
        let rows = canvas_db::graphql_reads::lti_asset_reports_for_submissions(pool, &[sub.id], !is_grader)
            .await.map_err(db_err)?;
        super::assets::reports(rows.iter(), !is_grader, super::assets::View::SpeedGrader, with_typename)
    };

    let mut s_obj = Map::new();
    s_obj.insert("ltiAssetReportsConnection".into(), conn_val);
    if with_typename {
        s_obj.insert("__typename".into(), Value::String("Submission".into()));
    }
    let mut data = Map::new();
    data.insert("submission".into(), Value::Object(s_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 29. GetModulesStudentQuery (read-only when progressions are up to date)
// ============================================================================

/// Both module lists use the same visibility and progression loaders.
/// The student document also selects statistics and progression detail.
pub(super) async fn get_modules(req: &GqlRequest, student_fields: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::legacy_node_id(req, &raw_id, "Course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        return null_field(req, "legacyNode");
    };


    let viewer_uid = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer_uid.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, is_admin, is_student) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false);
            };
            let u = viewer_uid;
            (
                p.grants(c, u, "read"),
                p.grants(c, u, "read_as_admin"),
                p.grants(c, u, "participate_as_student"),
            )
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return null_field(req, "legacyNode");
    }
    // Observer loaders read the selected student's saved data without
    // evaluating progressions on their behalf. Visibility uses the viewer.
    let observed = super::ops_modules::observed_module_student(req, course.id).await?;
    let target = observed.or_else(|| req.viewer_id());

    let Some(course_row) = mdb::find_course(pool, course.id)
        .await
        .map_err(db_err)?
    else {
        return null_field(req, "legacyNode");
    };
    let mut perm = crate::routes::modules::ModPerm::load(
        &req.call,
        GroupScope {
            users: viewer_uid.into_iter().collect(),
            courses: vec![CourseId(course.id)],
            ..Default::default()
        },
        None,
        &[],
        &[],
    )
    .await?;

    let modules = crate::routes::modules::modules_visible_to(
        pool,
        &mut perm,
        &course_row,
        req.viewer_id(),
    )
    .await?;

    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &modules,
        Some(100),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let mod_ids: Vec<i64> = page.edges.iter().map(|(_, m)| m.id).collect();

    let tags = super::ops_modules::visible_module_tags(req, &facts, course.id, &mod_ids, is_admin).await?;
    let mut visible_tag_ids_by_mod: HashMap<i64, HashSet<i64>> = HashMap::new();
    for tag in tags {
        if let Some(mid) = tag.context_module_id {
            visible_tag_ids_by_mod.entry(mid).or_default().insert(tag.id);
        }
    }

    let mut override_ids = HashSet::new();
    let mut stats_by_mod: HashMap<i64, (Option<NaiveDateTime>, i64)> = HashMap::new();
    if !student_fields {
        override_ids.extend(gdb::modules_with_active_overrides(pool, &mod_ids).await.map_err(db_err)?);
    } else if let Some(uid) = target {
        for r in gdb::student_module_submission_stats(pool, uid, &mod_ids, observed.is_some()).await.map_err(db_err)? {
            let entry = stats_by_mod.entry(r.context_module_id).or_insert((None, 0));
            entry.0 = entry.0.max(r.cached_due_date);
            if mod_stat_is_missing(&r, now) {
                entry.1 += 1;
            }
        }
    }

    // Load progressions; for students evaluate any missing or outdated progression
    // matching `ModuleProgressionLoader` (`app/graphql/types/module_type.rb`).
    let mut progs: HashMap<i64, mdb::ProgressionRow> = if let Some(uid) = target {
        mdb::progressions_for_user(pool, uid, &mod_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .filter_map(|p| p.context_module_id.map(|mid| (mid, p)))
            .collect()
    } else {
        HashMap::new()
    };

    if is_student && observed.is_none() && let Some(uid) = target {
        for (_, m) in &page.edges {
            if let Some(existing) = progs.get(&m.id).cloned() {
                if crate::routes::modules::progression_is_outdated(&existing, m, now) {
                    let updated = crate::routes::modules::progression::evaluate_existing(
                        pool,
                        &mut perm,
                        &course_row,
                        m,
                        existing,
                        now,
                    )
                    .await?;
                    progs.insert(m.id, updated);
                }
            } else if let Some(created) = crate::routes::modules::progression::evaluate_for(
                pool,
                &mut perm,
                &course_row,
                m,
                uid,
                now,
            )
            .await?
            {
                progs.insert(m.id, created);
            }
        }
    }

    let mut errors = Vec::new();
    let mut edges = Vec::with_capacity(page.edges.len());
    for (idx, m) in page.edges {
        let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let prereq_vals: Vec<Value> = prereqs
            .into_iter()
            .map(|p| {
                let mut pm = Map::new();
                pm.insert("id".into(), Value::String(p.id.to_string()));
                pm.insert("name".into(), Value::String(p.name.unwrap_or_default()));
                pm.insert("type".into(), Value::String(p.kind));
                Value::Object(pm)
            })
            .collect();

        let reqs = mdb::parse_completion_requirements(m.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let visible_set = visible_tag_ids_by_mod.get(&m.id);
        let req_vals: Vec<Value> = reqs
            .into_iter()
            .filter(|r| visible_set.is_some_and(|s| s.contains(&r.id)))
            .map(|r| {
                let mut rm = Map::new();
                rm.insert("id".into(), Value::String(r.id.to_string()));
                rm.insert("type".into(), Value::String(r.kind));
                rm.insert(
                    "minScore".into(),
                    r.min_score
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                rm.insert(
                    "minPercentage".into(),
                    r.min_percentage
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                Value::Object(rm)
            })
            .collect();

        let prog_val = match progs.get(&m.id) {
            Some(p) if !student_fields => json!({
                "id": encode_relay_id("ModuleProgression", p.id),
                "_id": p.id.to_string(),
                "collapsed": p.collapsed,
            }),
            Some(p) => {
                let met_vals = parse_prog_reqs(req, edges.len(), "requirementsMet", "requirements_met",
                    p.requirements_met.as_deref(), &mut errors)?;
                let inc_vals = parse_prog_reqs(req, edges.len(), "incompleteRequirements", "incomplete_requirements",
                    p.incomplete_requirements.as_deref(), &mut errors)?;
                let mut pm = Map::new();
                pm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("ModuleProgression", p.id)),
                );
                pm.insert("_id".into(), Value::String(p.id.to_string()));
                pm.insert(
                    "workflowState".into(),
                    Value::String(p.workflow_state.clone()),
                );
                pm.insert(
                    "collapsed".into(),
                    p.collapsed.map(Value::Bool).unwrap_or(Value::Null),
                );
                pm.insert("completedAt".into(), opt_iso8601(p.completed_at));
                pm.insert(
                    "completed".into(),
                    Value::Bool(p.workflow_state == "completed"),
                );
                pm.insert("locked".into(), Value::Bool(p.workflow_state == "locked"));
                pm.insert(
                    "unlocked".into(),
                    Value::Bool(p.workflow_state == "unlocked"),
                );
                pm.insert(
                    "started".into(),
                    Value::Bool(p.workflow_state == "started"),
                );
                pm.insert(
                    "currentPosition".into(),
                    p.current_position
                        .map(|v| Value::Number(v.into()))
                        .unwrap_or(Value::Null),
                );
                pm.insert("requirementsMet".into(), met_vals);
                pm.insert("incompleteRequirements".into(), inc_vals);
                Value::Object(pm)
            }
            None => Value::Null,
        };

        let (latest_due, missing_cnt) = stats_by_mod.get(&m.id).copied().unwrap_or((None, 0));
        let mut stats = Map::new();
        stats.insert(
            "latestDueAt".into(),
            latest_due
                .map(|d| Value::String(iso8601(d)))
                .unwrap_or(Value::Null),
        );
        stats.insert("missingAssignmentCount".into(), json!(missing_cnt));

        let items_count = visible_set.map_or(0, HashSet::len);
        let mut n = Map::new();
        n.insert("id".into(), Value::String(encode_relay_id("Module", m.id)));
        n.insert("_id".into(), Value::String(m.id.to_string()));
        n.insert(
            "name".into(),
            m.name.clone().map(Value::String).unwrap_or(Value::Null),
        );
        if !student_fields {
            n.insert("moduleItemsTotalCount".into(), json!(items_count));
        }
        n.insert(
            "position".into(),
            m.position
                .map(|v| Value::Number(v.into()))
                .unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(m.workflow_state == "active"));
        n.insert("unlockAt".into(), opt_iso8601(m.unlock_at));
        n.insert(
            "requirementCount".into(),
            m.requirement_count
                .map(|v| Value::Number(v.into()))
                .unwrap_or(Value::Null),
        );
        n.insert(
            "requireSequentialProgress".into(),
            m.require_sequential_progress
                .map(Value::Bool)
                .unwrap_or(Value::Null),
        );
        if !student_fields {
            n.insert("hasActiveOverrides".into(), json!(override_ids.contains(&m.id)));
        }
        n.insert("prerequisites".into(), Value::Array(prereq_vals));
        n.insert("completionRequirements".into(), Value::Array(req_vals));
        n.insert("progression".into(), prog_val);
        if student_fields {
            n.insert("submissionStatistics".into(), Value::Object(stats));
            n.insert("moduleItemsTotalCount".into(), json!(items_count));
        }

        let mut e = Map::new();
        e.insert("cursor".into(), Value::String(encode_cursor(idx)));
        e.insert("node".into(), Value::Object(n));
        edges.push(Value::Object(e));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut cobj = Map::new();
    cobj.insert("modulesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(cobj));
    if errors.is_empty() {
        Ok(req.call.json(data_response(data)))
    } else {
        Ok(req.call.json(json!({"errors": errors, "data": data})))
    }
}

fn parse_prog_reqs(
    req: &GqlRequest,
    edge: usize,
    field: &str,
    column: &str,
    raw: Option<&str>,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let values = progression_requirements(column, raw)?;
    for (index, value) in values.as_array().into_iter().flatten().enumerate() {
        if value["id"].is_null() || value["type"].is_null() {
            // Both fields are non-null. GraphQL bubbles the error through
            // the list's non-null elements to the nullable list itself.
            let leaf = if value["id"].is_null() { "id" } else { "type" };
            let path = ["legacyNode", "modulesConnection", "edges", "node", "progression", field, leaf];
            let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
            let (line, column) = super::helpers::field_path_pos(doc, &path).unwrap_or((1, 1));
            errors.push(json!({
                "message": format!("Cannot return null for non-nullable field Requirement.{leaf}"),
                "locations": [{"line": line, "column": column}],
                "path": ["legacyNode", "modulesConnection", "edges", edge, "node", "progression", field, index, leaf],
            }));
            return Ok(Value::Null);
        }
    }
    Ok(values)
}

pub(super) fn progression_requirements(column: &str, raw: Option<&str>) -> Result<Value, Fallback> {
    let items = crate::api::raised::yaml_array(column, raw)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let pairs = match item {
            canvas_core::yaml::Value::Hash(p)
            | canvas_core::yaml::Value::HashWithIndifferentAccess(p) => p,
            // ModuleProgressionType maps legacy scalar entries to a nil id.
            _ => vec![],
        };
        let mut id_val: Option<String> = None;
        let mut min_pct: Option<f64> = None;
        let mut min_score: Option<f64> = None;
        let mut score: Option<f64> = None;
        let mut kind: Option<String> = None;
        for (k, v) in pairs {
            let key = match k {
                canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
                _ => continue,
            };
            match key.as_str() {
                "id" => {
                    id_val = match v {
                        canvas_core::yaml::Value::Int(n) => Some(n.to_string()),
                        canvas_core::yaml::Value::Str(s) => Some(s),
                        _ => None,
                    }
                }
                "type" => {
                    kind = match v {
                        canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => {
                            Some(s)
                        }
                        _ => None,
                    }
                }
                "min_percentage" => {
                    min_pct = match v {
                        canvas_core::yaml::Value::Float(f) => Some(f),
                        canvas_core::yaml::Value::Int(n) => Some(n as f64),
                        _ => None,
                    }
                }
                "min_score" => {
                    min_score = match v {
                        canvas_core::yaml::Value::Float(f) => Some(f),
                        canvas_core::yaml::Value::Int(n) => Some(n as f64),
                        _ => None,
                    }
                }
                "score" => {
                    score = match v {
                        canvas_core::yaml::Value::Float(f) => Some(f),
                        canvas_core::yaml::Value::Int(n) => Some(n as f64),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        let mut rm = Map::new();
        rm.insert("id".into(), json!(id_val));
        rm.insert(
            "minPercentage".into(),
            min_pct
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        rm.insert(
            "minScore".into(),
            min_score
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        rm.insert(
            "score".into(),
            score
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        rm.insert("type".into(), json!(kind));
        out.push(Value::Object(rm));
    }
    Ok(Value::Array(out))
}

pub(super) fn mod_stat_is_missing(s: &gdb::ModuleSubmissionStatRow, now: NaiveDateTime) -> bool {
    if s.excused.unwrap_or(false) {
        return false;
    }
    if s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.grader_id.is_some() && s.late_policy_status.is_none() {
        return false;
    }
    if let Some(ref lps) = s.late_policy_status {
        if !lps.is_empty() {
            return lps == "missing";
        }
    }
    if s.submitted_at.is_some() {
        return false;
    }
    let Some(due) = s.cached_due_date else {
        return false;
    };
    if due >= now {
        return false;
    }
    if s.assignment_quiz_lti {
        return true;
    }
    let st = s.assignment_submission_types.as_deref().unwrap_or("");
    let types: Vec<&str> = st.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    !types.is_empty() && !types.iter().all(|x| matches!(*x, "none" | "not_graded" | "on_paper"))
}
