//! Scalar fields on object roots. Check the entire selection before
//! loading anything, then reuse the same node permissions as projections.

#[cfg(test)]
mod coverage;
mod account;
mod audit;
mod content;
mod course;
mod grading_settings;
mod learning;
mod lists;
mod outcome_groups;
mod objects;
mod outcomes;
mod preferences;
mod people;
mod settings;
mod tags;

use super::super::{GqlRequest, Outcome, helpers, ops_reads, variable_errors};
use super::*;
use crate::api::{Fallback, raised::db_err};
use serde_json::json;

/// Run a static mutation through the same input and selection logic as
/// directly supplied documents. The caller has already matched its hash.
pub(in super::super) async fn registered_mutation(req: &GqlRequest, text: &'static str) -> Outcome {
    // The request's own text, which hashes the same, places field errors
    // where Rails does.
    let own = async_graphql_parser::parse_query(&req.raw_query).ok();
    let op = match own.as_ref().and_then(|d| flatten_op(d, None, &req.variables)) {
        Some(op) => op,
        None => flatten_op(&parsed(text).expect("registered GraphQL mutation"), None, &req.variables)
            .expect("registered mutation fields"),
    };
    preferences::execute(req, &op).await.expect("registered mutation resolver")
}

struct Root<'a> {
    field: &'a Sel,
    kind: String,
    id: String,
    /// Every child resolves here. Only an anonymous root is planned
    /// without that: it answers null without reading a field unless the
    /// object is visible ([`unported`]).
    complete: bool,
}

/// What an anonymous viewer can be shown at a root is audited per loader
/// (`GraphQLNodeLoader` with no `current_user`). Other loaders still go to
/// the 500 for unported fields.
const ANONYMOUS_KINDS: &[&str] = &[
    "Course", "CourseBySis", "Account", "AccountBySis", "User", "Assignment", "AssignmentGroup",
    "AssignmentGroupBySis", "Term", "TermBySis", "Section", "Group", "GroupSet", "Conversation", "InternalSetting",
    "InternalSettingByName", "Module", "ModuleItem", "ModuleProgression", "Discussion", "DiscussionEntry", "Page",
    "File", "Folder", "MediaObject", "LearningOutcome", "LearningOutcomeGroup",
    "InstitutionalTag", "InstitutionalTagCategory", "PeerReviewSubAssignment", "AllocationRule", "Submission", "Rubric",
    "OutcomeCalculationMethod", "OutcomeProficiency", "Quiz", "GradingPeriod", "PostPolicy",
    "AllocationRule", "Progress", "CommentBankItem", "CustomGradeStatus",
    "StandardGradeStatus", "GradingPeriodGroup", "InstitutionalTagAssociation", "OutcomeFriendlyDescriptionType",
];

/// Scalars a root resolves without reading the viewer.
fn anonymous_supported(kind: &str, field: &Sel) -> bool {
    !field.sub
        && field.args.is_empty()
        && match field.name.as_str() {
            "id" | "_id" | "__typename" => true,
            "name" => matches!(kind, "Account" | "User" | "Course" | "InternalSetting"),
            "value" | "secret" | "createdAt" | "updatedAt" => kind == "InternalSetting",
            "shortName" | "pronouns" => kind == "User",
            "state" | "courseCode" | "assetString" => kind == "Course",
            "workflowState" => kind == "Account",
            _ => false,
        }
}

/// A visible anonymous root selecting a field this executor doesn't resolve.
fn unported(field: &Sel) -> Fallback {
    // write-safety: only visibility reads ran
    Fallback::raised(
        "NotImplementedError",
        format!("GraphQL document outside the ported fields: anonymous {}", field.name),
    )
}

fn argument(req: &GqlRequest, op: &Op, value: &GValue) -> Option<Value> {
    match value {
        GValue::Variable(n) => req.variables.get(n.as_str())
            .or(op.vars.get(n.as_str())?.1.as_ref()).cloned(),
        GValue::Object(fields) => Some(Value::Object(fields.iter().filter_map(|(name, v)| {
            argument(req, op, v).map(|value| (name.to_string(), value))
        }).collect())),
        GValue::List(values) => Some(Value::Array(values.iter().map(|v| argument(req, op, v).unwrap_or_default()).collect())),
        _ => value.clone().into_json().ok(),
    }
}

fn supported(kind: &str, field: &Sel) -> bool {
    if kind == "Account" && account::supported(field) {
        return true;
    }
    if kind == "LearningOutcomeGroup" {
        return outcome_groups::supported(field);
    }
    if kind == "LearningOutcome" {
        return learning::supported(field);
    }
    if people::supported(kind, field) || content::supported(kind, field) || outcomes::supported(kind, field) || objects::supported(kind, field) {
        return true;
    }
    if field.sub || !field.args.is_empty() {
        return false;
    }
    match field.name.as_str() {
        "id" | "_id" | "__typename" => true,
        "name" => matches!(kind, "Account" | "User" | "Course" | "InternalSetting"),
        "value" | "secret" | "createdAt" | "updatedAt" => kind == "InternalSetting",
        "shortName" | "pronouns" => kind == "User",
        "state" | "courseCode" | "assetString" => kind == "Course",
        "workflowState" => kind == "Account",
        _ => false,
    }
}

fn prepare<'a>(op: &'a Op, vars: &Map<String, Value>, field: &'a Sel, anonymous: bool) -> Option<Root<'a>> {
    if !anonymous && field.args.is_empty() && field.sub
        && matches!(field.name.as_str(), "allCourses" | "enrollmentInvitations")
    {
        let kind = if field.name == "allCourses" { "Course" } else { "Enrollment" };
        let complete = field.children.iter().all(|c| supported(kind, c) || (kind == "Course" && course::supported(c, false)));
        return Some(Root { field, kind: kind.into(), id: String::new(), complete });
    }
    if lists::supported(field) {
        return Some(Root { field, kind: "Collection".into(), id: String::new(), complete: true });
    }
    if field.name == "auditLogs" && audit::supported(field) {
        return Some(Root { field, kind: "AuditLogs".into(), id: String::new(), complete: true });
    }
    if field.name == "internalSettings"
        && field.args.is_empty()
        && field.sub
        && field
            .children
            .iter()
            .all(|c| supported("InternalSetting", c))
    {
        return Some(Root {
            field,
            kind: "InternalSetting".into(),
            id: String::new(),
            complete: true,
        });
    }
    if field.name == "internalSetting"
        && field.sub
        && field
            .children
            .iter()
            .all(|c| supported("InternalSetting", c))
    {
        let mut selected = None;
        let mut keys = HashSet::new();
        for (key, value) in &field.args {
            if !keys.insert(key) {
                return None;
            }
            let (ty, loader) = match key.as_str() {
                "id" => ("ID", "InternalSetting"),
                "name" => ("String", "InternalSettingByName"),
                _ => return None,
            };
            let input = match value {
                GValue::Variable(name) => {
                    let (decl, default, _) = op.vars.get(name.as_str())?;
                    if decl.trim_end_matches('!') != ty {
                        return None;
                    }
                    vars.get(name.as_str())
                        .or(default.as_ref())
                        .cloned()
                        .unwrap_or(Value::Null)
                }
                _ => super::super::variables::literal(ty, value)?,
            };
            if !input.is_null() {
                if selected.is_some() {
                    selected = None;
                    break;
                }
                let id = input
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| input.to_string());
                selected = Some((loader, id));
            }
        }
        let (loader, id) = selected.unwrap_or_default();
        return Some(Root {
            field,
            kind: loader.into(),
            id,
            complete: true,
        });
    }
    if field.name == "myInboxSettings"
        && field.args.is_empty()
        && field.sub
        && field.children.iter().all(|c| {
            !c.sub
                && c.args.is_empty()
                && matches!(
                    c.name.as_str(),
                    "_id"
                        | "userId"
                        | "useSignature"
                        | "signature"
                        | "useOutOfOffice"
                        | "outOfOfficeFirstDate"
                        | "outOfOfficeLastDate"
                        | "outOfOfficeSubject"
                        | "outOfOfficeMessage"
                        | "createdAt"
                        | "updatedAt"
                        | "__typename"
                )
        })
    {
        return Some(Root {
            field,
            kind: "InboxSettings".into(),
            id: String::new(),
            complete: true,
        });
    }
    // `QueryType#course` and its siblings raise unless exactly one of
    // `id` and `sisId` is non-null.
    if matches!(field.name.as_str(), "account" | "course" | "assignment" | "assignmentGroup" | "term")
        && field.sub
        && field.args.iter().all(|(k, _)| k == "id" || k == "sisId")
        && field.args.iter().filter(|(_, v)| !null_argument(op, vars, v)).count() != 1
    {
        return Some(Root { field, kind: String::new(), id: String::new(), complete: true });
    }
    let (kind, arg) = match (field.name.as_str(), field.args.as_slice()) {
        (name, [(k, v)]) if k == "id" || k == "sisId" => {
            let kind = match name {
                "account" => "Account",
                "course" => "Course",
                "assignmentGroup" => "AssignmentGroup",
                "term" => "Term",
                "assignment" => "Assignment",
                "node" if k == "id" => "Node",
                "user" if k == "id" => "User",
                "submission" if k == "id" => "Submission",
                "rubric" if k == "id" => "Rubric",
                "folder" if k == "id" => "Folder",
                "institutionalTag" if k == "id" => "InstitutionalTag",
                "institutionalTagCategory" if k == "id" => "InstitutionalTagCategory",
                "peerReviewSubAssignment" if k == "id" => "PeerReviewSubAssignment",
                "moduleItem" if k == "id" => "ModuleItem",
                "learningOutcomeGroup" if k == "id" => "LearningOutcomeGroup",
                "learningOutcome" if k == "id" => "LearningOutcome",
                "outcomeCalculationMethod" if k == "id" => "OutcomeCalculationMethod",
                "outcomeProficiency" if k == "id" => "OutcomeProficiency",
                _ => return None,
            };
            (kind, v)
        }
        ("legacyNode", [(k, v), (t, GValue::Enum(ty))]) if k == "_id" && t == "type" => {
            (ty.as_str(), v)
        }
        ("legacyNode", [(k, v), (t, GValue::Variable(n))]) if k == "_id" && t == "type" => {
            let (decl, default, _) = op.vars.get(n.as_str())?;
            if decl != "NodeType!" {
                return None;
            }
            let name = vars.get(n.as_str()).or(default.as_ref())?.as_str()?;
            (schema().get_key_value(name)?.0.as_str(), v)
        }
        _ => return None,
    };
    let sis = field.args[0].0 == "sisId";
    let id = match arg {
        GValue::String(s) => s.clone(),
        GValue::Number(n) if !sis && (n.is_i64() || n.is_u64()) => n.to_string(),
        GValue::Variable(n) => {
            let (ty, default, _) = op.vars.get(n.as_str())?;
            if sis {
                if !matches!(ty.as_str(), "String!" | "String") {
                    return None;
                }
            } else if ty != "ID!"
                && !(ty == "ID"
                    && (matches!(kind, "Account" | "Course" | "AssignmentGroup" | "Term" | "Submission")
                        || default.is_some()))
            {
                return None;
            }
            let v = vars.get(n.as_str()).or(default.as_ref())?;
            if v.is_i64() || v.is_u64() {
                v.to_string()
            } else {
                v.as_str()?.to_owned()
            }
        }
        _ => return None,
    };
    let (loader, id) = if kind == "Node" {
        helpers::decode_relay_id(&id)?
    } else if sis {
        (format!("{kind}BySis"), id)
    } else {
        (kind.to_owned(), id)
    };
    // These Relay types expose IDs through notification preferences but
    // GraphQLNodeLoader has no loader for either type.
    if field.name == "node" && matches!(loader.as_str(), "CommunicationChannel" | "NotificationPolicy") {
        return Some(Root { field, kind: loader, id, complete: true });
    }
    if !field.sub || !helpers::NODE_LOADER_TYPES.contains(&loader.as_str()) {
        return None;
    }
    if anonymous && !ANONYMOUS_KINDS.contains(&loader.as_str()) {
        return None;
    }
    let kind = match loader.as_str() {
        "SubAssignment" => "Assignment",
        "InternalSettingByName" => "InternalSetting",
        _ => loader.strip_suffix("BySis").unwrap_or(&loader),
    };
    let mut keys = HashMap::new();
    let mut complete = true;
    for f in &field.children {
        if !applies(f, kind) {
            continue;
        }
        if keys.insert(&f.key, &f.name).is_some_and(|n| n != &f.name) {
            return None;
        }
        let course_field = kind == "Course" && course::supported(f, anonymous);
        if course::grading::root_kind(kind) {
            complete &= supported(kind, f) || course::grading::supported(kind, f);
        } else if anonymous {
            complete &= (matches!(kind, "AllocationRule" | "Progress" | "Module" | "ModuleItem" | "LearningOutcome" | "LearningOutcomeGroup")
                && supported(kind, f))
                || anonymous_supported(kind, f)
                || (matches!(kind, "GroupSet" | "Group" | "Section" | "Term") && people::supported(kind, f))
                || course_field
                || (matches!(kind, "Course" | "OutcomeProficiency" | "OutcomeCalculationMethod") && outcomes::supported(kind, f));
        } else if matches!(kind, "Conversation" | "InstitutionalTag" | "InstitutionalTagCategory" | "InstitutionalTagAssociation" | "GradingPeriodGroup" | "OutcomeFriendlyDescriptionType") && !supported(kind, f) {
            complete = false;
        } else if !supported(kind, f) && !course_field {
            return None;
        }
    }
    Some(Root {
        field,
        kind: loader,
        id,
        complete,
    })
}

/// An argument Ruby receives as `nil`: a null literal, or a variable that
/// is null, absent or undeclared without a default.
fn null_argument(op: &Op, vars: &Map<String, Value>, value: &GValue) -> bool {
    match value {
        GValue::Null => true,
        GValue::Variable(n) => vars
            .get(n.as_str())
            .or_else(|| op.vars.get(n.as_str()).and_then(|(_, default, _)| default.as_ref()))
            .is_none_or(Value::is_null),
        _ => false,
    }
}

fn applies(field: &Sel, kind: &str) -> bool {
    field
        .conds
        .iter()
        .all(|c| schema()[c].possible.contains(kind))
}

async fn resolve(
    req: &GqlRequest,
    op: &Op,
    root: Root<'_>,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let Root { field, kind, id, complete } = root;
    if matches!(kind.as_str(), "CommunicationChannel" | "NotificationPolicy") {
        return Err(Fallback::raised("GraphQLNodeLoader::UnsupportedTypeError", format!("don't know how to load {kind}")));
    }
    if kind == "Collection" {
        return Box::pin(lists::resolve(req, op, field, errors)).await;
    }
    if kind == "AuditLogs" {
        return audit::resolve(req, op, field, errors).await;
    }
    if field.name == "internalSettings" {
        return settings::list(req, field).await;
    }
    if kind.is_empty() {
        let which = if field.name == "internalSetting" { "id or name" } else { "id or sisId" };
        errors.push(json!({"message":format!("Must specify exactly one of {which}"),
            "locations":[{"line":field.pos.line,"column":field.pos.column}], "path":[field.key]}));
        return Ok(Value::Null);
    }
    if kind == "InboxSettings" {
        // `my_inbox_settings`: `... if context[:current_user]`
        if !req.authenticated {
            return Ok(Value::Null);
        }
        let zone = crate::time_parse::request_zone(&req.call.ctx).await?;
        let Some(row) =
            super::super::node_context::preferences(req, &req.user_id.to_string()).await?
        else {
            return Ok(Value::Null);
        };
        let attrs = preferences::inbox_fields(row, &zone);
        return Ok(Value::Object(
            field
                .children
                .iter()
                .map(|c| (c.key.clone(), attrs[&c.name].clone()))
                .collect(),
        ));
    }
    if field.name == "allCourses" || field.name == "enrollmentInvitations" {
        let ids: Vec<i64> = if field.name == "allCourses" {
            super::super::ops_wave10::all_courses(req).await?.into_iter().map(|c| c.id).collect()
        } else {
            canvas_db::dashboard_rows::dashboard_invitations(req.call.ctx.app.db.default_pool(), req.user_id)
                .await?.into_iter().map(|e| e.id).collect()
        };
        let mut nodes = Vec::with_capacity(ids.len());
        for id in ids {
            if !complete { return Err(unported(field)); }
            nodes.push(Box::pin(resolve_node(req, op, field, &kind, id, &id.to_string(), complete, errors)).await?);
        }
        return Ok(Value::Array(nodes));
    }
    let raw = match field.name.as_str() {
        "node" | "legacyNode" => id,
        _ if kind.ends_with("BySis") || kind == "InternalSettingByName" => id,
        _ => match helpers::prepare_relay_or_legacy_id(&id, &kind) {
            helpers::Prepared::Id(s) => s,
            // `GraphQLNodeLoader` loads the module item's module through
            // `AssociationLoader` before it checks for a missing tag.
            helpers::Prepared::WrongType if kind == "ModuleItem" => return Err(helpers::missing_module()),
            helpers::Prepared::WrongType => return Ok(Value::Null),
            helpers::Prepared::InvalidInput => {
                errors.push(helpers::invalid_input_error(
                    &req.raw_query,
                    &[&field.key],
                    &id,
                ));
                return Ok(Value::Null);
            }
        },
    };
    let (kind, id) = helpers::node_key(req, &kind, &raw).await?;
    Box::pin(resolve_node(req, op, field, kind, id, &raw, complete, errors)).await
}

async fn resolve_node(req: &GqlRequest, op: &Op, field: &Sel, kind: &str, id: i64, raw: &str,
    complete: bool, errors: &mut Vec<Value>) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut account_row = None;
    let attrs = match kind {
        "InternalSetting" => {
            if id == crate::api::find::NO_ROW {
                return Ok(Value::Null);
            }
            let row = settings::by_id(req, id).await?;
            if row.is_null() {
                return Ok(Value::Null);
            }
            if !complete {
                return Err(unported(field));
            }
            row
        }
        "User" => {
            if !ops_reads::legacy_user_visible(req, id).await? {
                return Ok(Value::Null);
            }
            if !complete {
                return Err(unported(field));
            }
            if field.children.iter().any(|c| !anonymous_supported(kind, c) && people::supported(kind, c)) {
                Box::pin(people::attributes(req, op, kind, id, field, None)).await?
            } else {
                let Some(user) = canvas_db::users::profile(pool, id).await.map_err(db_err)? else {
                    return Ok(Value::Null);
                };
                json!({"name":user.name, "shortName":user.short_name(), "pronouns":user.pronouns})
            }
        }
        "Account" => {
            if !helpers::membership_visible(req, kind, id).await? {
                return Ok(Value::Null);
            }
            if !complete {
                return Err(unported(field));
            }
            let Some(row) = canvas_db::accounts_rows::find_account(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let attrs = json!({"name":row.name, "workflowState":row.workflow_state});
            account_row = Some(row);
            attrs
        }
        "Course" => {
            if field.name != "allCourses" && !ops_reads::course_rights_pair(req, id, "read", "read_as_admin")
                .await?
                .0
            {
                return Ok(Value::Null);
            }
            if !complete {
                return Err(unported(field));
            }
            let Some(row) = canvas_db::graphql_rows::find_course(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let code = canvas_db::graphql_reads::course_name_code(pool, id)
                .await
                .map_err(db_err)?
                .and_then(|(_, c)| c);
            json!({"name":row.name, "courseCode":code, "state":row.workflow_state, "assetString":format!("course_{id}")})
        }
        _ => {
            // `assignment(id:)` loads an `AbstractAssignment` of `include_types`
            // (default `["Assignment"]`), not any assignment node.
            if field.name == "assignment"
                && field.args.first().is_some_and(|(k, _)| k == "id")
                && canvas_db::graphql_reads::student_assignment(pool, id)
                    .await
                    .map_err(db_err)?
                    .is_none_or(|a| a.kind.as_deref() != Some("Assignment"))
            {
                return Ok(Value::Null);
            }
            let node = if field.name == "enrollmentInvitations" {
                json!({})
            } else {
                helpers::other_node(req, kind, id, false).await?
            };
            if node.is_null() {
                return Ok(Value::Null);
            }
            if !complete {
                return Err(unported(field));
            }
            if course::grading::root_kind(kind) {
                return Box::pin(course::grading::root(req, op, kind, id, field, errors)).await;
            }
            if kind == "ModuleProgression" {
                return content::progression_node(req, id, field, errors).await;
            }
            if field.children.iter().any(|c| applies(c, kind) && content::supported(kind, c)) {
                return Box::pin(content::project(req, op, kind, id, field)).await;
            }
            if kind == "LearningOutcomeGroup" {
                return outcome_groups::resolve(req, op, id, field, errors).await;
            }
            if kind == "LearningOutcome" {
                return learning::resolve(req, op, id, field, errors).await;
            }
            if matches!(kind, "OutcomeProficiency" | "OutcomeCalculationMethod") {
                return outcomes::resolve(req, op, kind, id, field).await;
            }
            if field.children.iter().any(|c| people::supported(kind, c)) {
                Box::pin(people::attributes(req, op, kind, id, field, None)).await?
            } else if field
                .children
                .iter()
                .any(|c| applies(c, kind) && objects::supported(kind, c))
            {
                let attrs = objects::attributes(req, kind, id, field).await?;
                if attrs.is_null() {
                    return Ok(Value::Null);
                }
                attrs
            } else {
                node
            }
        }
    };
    let mut result = Map::new();
    let mut course_ctx = None;
    for child in field.children.iter().filter(|c| applies(c, kind)) {
        if kind == "User" && matches!(child.name.as_str(), "notificationPreferencesEnabled" | "totalRecipients") && attrs[&child.name].is_null() {
            errors.push(json!({"message":format!("Cannot return null for non-nullable field User.{}", child.name),
                "locations":[{"line":child.pos.line,"column":child.pos.column}],"path":[field.key,child.key]}));
            return Ok(Value::Null);
        }
        let value = match child.name.as_str() {
            "__typename" => json!(kind),
            // PeerReviewSubAssignment inherits AssignmentType's global_id_field.
            "id" if kind == "PeerReviewSubAssignment" => json!(helpers::encode_relay_id("Assignment", id)),
            "id" if kind == "MediaObject" => json!(helpers::encode_relay_id(kind, &raw)),
            "id" => json!(helpers::encode_relay_id(kind, id)),
            "_id" if kind == "MediaObject" => json!(raw),
            "_id" => json!(id.to_string()),
            name if outcomes::kind(kind, name).is_some() => {
                outcomes::resolve(req, op, kind, id, child).await?
            }
            _ if kind == "Account" && account::supported(child) => {
                let row = account_row.as_ref().ok_or(Fallback::NOT_FOUND)?;
                account::resolve(req, op, row, field, child, errors).await?
            }
            _ if kind == "Course" && course::supported(child, !req.authenticated) => {
                if course_ctx.is_none() {
                    course_ctx = course::Course::load(req, id).await?;
                }
                match course_ctx.as_mut() {
                    Some(course) => Box::pin(course::resolve(req, op, course, &field.key, child, errors)).await?,
                    None => Value::Null,
                }
            }
            "recipients" if kind == "User" => {
                let mut value = settings::select(child, &attrs["recipients"]);
                people::context_errors(field, child, &mut value, errors);
                value
            }
            name if people::supported(kind, child) => settings::select(child, &attrs[name]),
            name if child.sub && !attrs[name].is_null() => Value::Object(
                child
                    .children
                    .iter()
                    .map(|c| (c.key.clone(), attrs[name][&c.name].clone()))
                    .collect(),
            ),
            name => attrs[name].clone(),
        };
        result.insert(child.key.clone(), value);
    }
    Ok(Value::Object(result))
}

enum Read<'a> {
    Direct(Root<'a>),
    Meta(&'a str),
    /// A root that answers the same for every anonymous viewer.
    Fixed(&'a str, Value),
    Project(super::super::Projection),
}

/// `QueryType` roots that return before reading anything when there is
/// no `current_user`.
fn anonymous_fixed(field: &Sel) -> Option<Value> {
    match field.name.as_str() {
        // `current_user&.cached_currentish_enrollments`
        "allCourses" => Some(Value::Null),
        // `return [] unless context[:current_user]`
        "accountNotifications" | "enrollmentInvitations" => Some(json!([])),
        _ => None,
    }
}

fn project_root(
    op: &Op,
    field: &Sel,
    vars: &Map<String, Value>,
    candidates: &[(String, String)],
    limits: Limits,
) -> Option<Plan> {
    fn collect(field: &Sel, used: &mut HashSet<String>) {
        for (_, value) in &field.args {
            collect_vars(value, used);
        }
        for child in &field.children {
            collect(child, used);
        }
    }
    let mut used = HashSet::new();
    collect(field, &mut used);
    let mut part = op.clone();
    part.root = vec![field.clone()];
    part.vars.retain(|key, _| used.contains(key));
    let inputs = vars
        .iter()
        .filter(|(key, _)| used.contains(*key))
        .map(|(key, v)| (key.clone(), v.clone()))
        .collect();
    let mut plan = plan_fields(
        &part,
        op.name.as_deref().unwrap_or(""),
        &inputs,
        candidates,
        Some(limits),
    )?;
    plan.bindings.get_or_insert(inputs);
    Some(plan)
}

pub(in super::super) async fn execute(
    req: &mut GqlRequest,
    limits: Limits,
    candidates: &[(String, String)],
) -> Option<Outcome> {
    if token_count(&req.raw_query) > limits.tokens {
        return None;
    }
    let doc = async_graphql_parser::parse_query(&req.raw_query).ok()?;
    let op = flatten_op(
        &doc,
        (!req.op_name.is_empty()).then_some(&req.op_name),
        &req.variables,
    )?;
    if op.aliases > limits.aliases || op.directives > limits.directives || op.root.is_empty() {
        return None;
    }
    let anonymous = !req.authenticated;
    if anonymous && op.mutation {
        return None;
    }
    if op.mutation {
        if let Some(result) = settings::execute(req, &op).await {
            return Some(result);
        }
        // write-safety-reset: settings::execute returns None only before dispatch.
        return preferences::execute(req, &op).await;
    }
    // Finish planning every root before a resolver can perform a lazy write.
    let mut keys = HashSet::new();
    let mut roots = Vec::new();
    let mut meta_fields = Vec::new();
    for field in &op.root {
        if !keys.insert(&field.key) {
            return None;
        }
        roots.push(if field.name.starts_with("__") {
            meta_fields.push(field.clone());
            Read::Meta(&field.key)
        } else if let Some(value) = anonymous.then(|| anonymous_fixed(field)).flatten() {
            Read::Fixed(&field.key, value)
        } else if let Some(root) = prepare(&op, &req.variables, field, anonymous) {
            Read::Direct(root)
        } else if op.root.len() > 1 {
            let plan = project_root(
                &op,
                field,
                &req.variables,
                candidates,
                limits,
            )?;
            Read::Project(super::super::Projection::new(plan, req.authenticated)?)
        } else {
            return None;
        });
    }
    // An argument error root answers whatever it selects, so the document
    // must pass static validation first (graphql-ruby validates before
    // any resolver runs).
    let validate = anonymous || roots.iter().any(|r| {
        matches!(r, Read::Direct(root) if root.kind.is_empty() || matches!(
            root.kind.as_str(),
            "Course" | "Account" | "AccountBySis" | "Collection" | "InstitutionalTag" | "InstitutionalTagCategory"
        ))
    });
    if validate
        && super::super::validate::errors(&req.raw_query, None, Some(&req.variables), super::super::validate::Tuning::DEFAULT)
            .is_some()
    {
        return None;
    }
    let metadata = meta::fields(&op, &req.variables, &meta_fields)?;
    Some(
        async {
            if let Some(error) = variable_errors(&req.call, &req.raw_query, &req.variables).await? {
                return Ok(error);
            }
            let mut errors = Vec::new();
            let mut data = Map::new();
            for root in roots {
                match root {
                    Read::Direct(root) => {
                        data.insert(
                            root.field.key.clone(),
                            Box::pin(resolve(req, &op, root, &mut errors)).await?,
                        );
                    }
                    Read::Meta(key) => {
                        data.insert(key.to_owned(), metadata[key].clone());
                    }
                    Read::Fixed(key, value) => {
                        data.insert(key.to_owned(), value);
                    }
                    Read::Project(plan) => {
                        let answer = match super::super::projected_answer(req, plan).await? {
                            Ok((_, answer)) => answer,
                            Err(response) => return Ok(response),
                        };
                        if let Some(list) = answer["errors"].as_array() {
                            errors.extend(list.iter().cloned());
                        }
                        if let Some(fields) = answer["data"].as_object() {
                            data.extend(fields.clone());
                        } else {
                            return Ok(req.call.json(answer));
                        }
                    }
                }
            }
            let body = if errors.is_empty() {
                json!({"data": data})
            } else {
                json!({"errors": errors, "data": data})
            };
            Ok(req.call.json(body))
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_fields_still_require_input_types() {
        let doc = async_graphql_parser::parse_query(
            "query Bad($id: Course) { user(id: $id) @skip(if: true) { name } __typename }",
        )
        .unwrap();
        assert!(flatten_op(&doc, Some("Bad"), &Map::new()).is_none());
    }

    #[test]
    fn repeated_roots_bind_only_their_own_variables() {
        let doc = async_graphql_parser::parse_query(
            "query Together($a: ID!, $b: ID!) {
                one: course(id: $a) { name }
                two: course(id: $b) { courseCode }
                __typename
            }",
        )
        .unwrap();
        let vars = json!({"a":"1", "b":"2", "courseId":"stale"});
        let vars = vars.as_object().unwrap();
        let op = flatten_op(&doc, Some("Together"), vars).unwrap();
        let known = vec![(
            "test".into(),
            "query One($courseId: ID!) { course(id: $courseId) { name courseCode } }".into(),
        )];
        for (field, expected) in op.root.iter().take(2).zip(["1", "2"]) {
            let plan = project_root(&op, field, vars, &known, Limits::DEFAULT).unwrap();
            assert_eq!(
                Value::Object(plan.bindings.unwrap()),
                json!({"courseId":expected})
            );
        }
        assert_eq!(
            meta::fields(&op, vars, &op.root[2..]),
            Some(json!({"__typename":"Query"}))
        );
    }
}
