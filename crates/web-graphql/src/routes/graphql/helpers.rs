//! Shared GraphQL helpers matching `graphql-ruby` 2.5.23 / `CanvasSchema`:
//! - Relay Global IDs (`GraphQL::Schema::UniqueWithinType` = Base64 standard `"{Type}-{id}"`)
//! - Relay Connection cursors (`GraphQL::Schema::Base64Encoder` = Base64 urlsafe no-pad 1-based index)
//! - Connection slicing (`ArrayConnection` / `ActiveRecordRelationConnection` semantics)
//! - Execution error and mutation validation error JSON shapes
//! - ISO8601 `DateTime` formatting (`Types::DateTimeType`)

pub use canvas_web_core::routes::graphql::helpers::*;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};

/// `GraphQLTuning` defaults from `lib/canvas/plugins/default_plugins.rb`.
pub const DEFAULT_PAGE_SIZE: usize = 20;
pub const DEFAULT_MAX_PAGE_SIZE: usize = 100;

/// `GraphQL::Schema::UniqueWithinType.encode(type_name, id)`.
pub fn encode_relay_id(type_name: &str, id: impl std::fmt::Display) -> String {
    STANDARD.encode(format!("{type_name}-{id}"))
}

/// `GraphQL::Schema::UniqueWithinType.decode(relay_id)`.
pub fn decode_relay_id(relay_id: &str) -> Option<(String, String)> {
    let bytes = decode_relay_bytes(relay_id)?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (ty, id) = decoded.split_once('-')?;
    Some((ty.to_string(), id.to_string()))
}

/// Whether graphql-ruby's `Base64Encoder.decode` raises `Invalid input: "<id>"`
/// on this id: Ruby's `Base64.urlsafe_decode64` (`-_` to `+/`, padded to a
/// multiple of 4 when it has no `=`, then strict) fails.
pub fn relay_id_invalid_input(relay_id: &str) -> bool {
    decode_relay_bytes(relay_id).is_none()
}

fn decode_relay_bytes(raw: &str) -> Option<Vec<u8>> {
    let mut padded = raw.replace('-', "+").replace('_', "/");
    if !padded.ends_with('=') {
        while padded.len() % 4 != 0 {
            padded.push('=');
        }
    }
    STANDARD.decode(padded).ok()
}

/// The types `GraphQLNodeLoader.load` knows; any other raises
/// `UnsupportedTypeError` (a 500).
pub(super) const NODE_LOADER_TYPES: &[&str] = &["Account", "AccountBySis", "AccountNotification", "Course", "CustomGradeStatus", "StandardGradeStatus", "CourseBySis", "Assignment", "SubAssignment", "AbstractAssignment", "PeerReviewSubAssignment", "AssignmentBySis", "Section", "SectionBySis", "User", "Enrollment", "Group", "GroupBySis", "GroupSet", "GroupSetBySis", "GradingPeriod", "GradingPeriodGroup", "InternalSetting", "InternalSettingByName", "MyInboxSettings", "MediaObject", "Module", "ModuleItem", "Page", "PostPolicy", "ScheduledPost", "File", "AssignmentGroup", "AssignmentGroupBySis", "Discussion", "DiscussionEntry", "Quiz", "Submission", "SubmissionByAssignmentAndUser", "SubmissionByAssignmentAndAnonymousId", "Progress", "Rubric", "Term", "TermBySis", "OutcomeCalculationMethod", "OutcomeProficiency", "LearningOutcomeGroup", "Conversation", "LearningOutcome", "Folder", "CommentBankItem", "OutcomeFriendlyDescriptionType", "ModuleProgression", "UsageRights", "AllocationRule", "InstitutionalTag", "InstitutionalTagAssociation", "InstitutionalTagCategory"];

/// The type `CanvasSchema.object_from_id` reads from a base64-valid relay id:
/// the decoded bytes up to the first `-` (all of them without one).
pub fn relay_id_type(relay_id: &str) -> Option<Vec<u8>> {
    let bytes = decode_relay_bytes(relay_id)?;
    Some(bytes.split(|b| *b == b'-').next().unwrap_or_default().to_vec())
}

/// Whether `node(id:)` raises `UnsupportedTypeError` on this id.
pub fn relay_id_unsupported_type(relay_id: &str) -> bool {
    relay_id_type(relay_id).is_some_and(|t| !NODE_LOADER_TYPES.iter().any(|k| k.as_bytes() == t.as_slice()))
}

/// Position of the root field `name` in `doc` (1-based line and column).
pub fn root_field_pos(doc: &str, name: &str) -> Option<(usize, usize)> {
    field_path_pos(doc, &[name])
}

/// Position of the field at `path` (field names or aliases from the root,
/// looking through inline fragments) in `doc`.
pub fn field_path_pos(doc: &str, path: &[&str]) -> Option<(usize, usize)> {
    use async_graphql_parser::Positioned;
    use async_graphql_parser::types::{DocumentOperations, Field, FragmentDefinition, Selection};
    use std::collections::HashMap;
    fn find<'a>(
        items: &'a [Positioned<Selection>],
        frags: &'a HashMap<async_graphql_value::Name, Positioned<FragmentDefinition>>,
        name: &str,
    ) -> Option<&'a Positioned<Field>> {
        items.iter().find_map(|i| match &i.node {
            Selection::Field(f) if f.node.name.node.as_str() == name || f.node.response_key().node.as_str() == name => {
                Some(f)
            }
            Selection::Field(_) => None,
            Selection::InlineFragment(fr) => find(&fr.node.selection_set.node.items, frags, name),
            Selection::FragmentSpread(sp) => frags
                .get(&sp.node.fragment_name.node)
                .and_then(|fd| find(&fd.node.selection_set.node.items, frags, name)),
        })
    }
    let d = async_graphql_parser::parse_query(doc).ok()?;
    let op = match &d.operations {
        DocumentOperations::Single(op) => op,
        DocumentOperations::Multiple(ops) => ops.values().next()?,
    };
    let mut items = &op.node.selection_set.node.items;
    let mut pos = None;
    for name in path {
        let f = find(items, &d.fragments, name)?;
        pos = Some((f.pos.line, f.pos.column));
        items = &f.node.selection_set.node.items;
    }
    pos
}

/// GraphQL::ExecutionError#to_h includes locations when the error
/// has a source node. An error with only a path still belongs to that
/// field and must not be attributed to an invented line or column.
pub fn error_at(doc: &str, path: &[&str], message: &str) -> Value {
    let mut err = Map::new();
    err.insert("message".into(), json!(message));
    if let Some((line, column)) = field_path_pos(doc, path) {
        err.insert("locations".into(), json!([{"line": line, "column": column}]));
    }
    err.insert("path".into(), json!(path));
    Value::Object(err)
}

pub fn invalid_input_error(doc: &str, path: &[&str], raw: &str) -> Value {
    let message = format!("Invalid input: {}", crate::api::raised::ruby_inspect_str(raw));
    error_at(doc, path, &message)
}

/// One id in a list argument (`userIds: [$id]`) through
/// `relay_or_legacy_ids_prepare_func(expected)`, as `where(id:)` and
/// `Shard.global_id_for` read it.
#[derive(Debug, PartialEq)]
pub enum ListId {
    /// The row id ([`NO_ROW`](crate::api::find::NO_ROW) for one no row has).
    Id(i64),
    /// A relay id of another type: [`prepared_list_error`]'s 500 once the
    /// field runs.
    WrongType,
    /// Not base64: [`invalid_input_error`] on the field.
    InvalidInput,
}

/// List arguments feed Active Record WHERE predicates, not IDLoader.
pub fn list_id(raw: &str, expected: &str) -> ListId {
    use crate::api::find::{NO_ROW, where_id};
    match prepare_relay_or_legacy_id(raw, expected) {
        Prepared::Id(t) => ListId::Id(where_id(&t).unwrap_or(NO_ROW)),
        Prepared::WrongType => ListId::WrongType,
        Prepared::InvalidInput => ListId::InvalidInput,
    }
}

/// `Invalid input` raised by an id argument's prepare on the field at
/// `path`: that field is null, its parents are objects.
pub fn path_invalid_input(req: &super::GqlRequest, path: &[&str], raw: &str) -> super::Outcome {
    let mut data = Value::Null;
    for field in path.iter().rev() {
        data = json!({(*field): data});
    }
    let error = invalid_input_error(&req.raw_query, path, raw);
    Ok(req.call.json(json!({"errors": [error], "data": data})))
}

/// `raise GraphQL::ExecutionError, message` in root field `field`, which is
/// null. In a mutation it also rolls back what the field wrote
/// (`PostgresTimeoutFieldExtension` runs each mutation in a transaction), so
/// answer it before any write.
pub fn root_field_error(req: &super::GqlRequest, field: &str, message: &str) -> super::Outcome {
    let error = error_at(&req.raw_query, &[field], message);
    Ok(req.call.json(json!({"errors": [error], "data": {field: null}})))
}

/// [`root_field_error`] with `I18n.t(default, vars)`, in the request's
/// locale (`set_locale` with no context).
pub async fn root_field_error_t(
    req: &super::GqlRequest,
    field: &str,
    default: &str,
    vars: &[(&str, &str)],
) -> super::Outcome {
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    root_field_error(req, field, &crate::i18n::t_inferred(&locale, default, vars))
}

/// `legacyNode(type: Module)` of an id with no row: `GraphQLNodeLoader`
/// hands `nil` to `AssociationLoader`, which raises (Rails' 500).
pub fn missing_module() -> crate::api::Fallback {
    crate::api::Fallback::after_write(crate::after_write::RubyError {
        class: "NoMethodError",
        message: "undefined method 'association' for nil".into(),
    })
}

/// `legacyNode(type: Discussion)` of an id with no row: `GraphQLNodeLoader`
/// calls `topic.grants_right?` before any nil check (Rails' 500).
pub fn missing_discussion() -> crate::api::Fallback {
    crate::api::Fallback::nil_method("grants_right?")
}

/// Active Record constantizes a polymorphic type before loading the row.
pub(super) fn missing_context_type(kind: &str) -> crate::api::Fallback {
    crate::api::Fallback::raised("NameError", format!("uninitialized constant {kind}"))
}

/// The row id `legacyNode(_id: raw)` loads for a type whose
/// `GraphQLNodeLoader` branch raises `missing` when nothing loads
/// (a relay id, a non-numeric id, an id with no row is checked by the
/// caller): [`missing_discussion`], [`missing_module`].
pub async fn node_row_id(
    req: &super::GqlRequest,
    raw: &str,
    kind: &str,
    missing: fn() -> crate::api::Fallback,
) -> Result<i64, crate::api::Fallback> {
    loader_id(req, raw, kind).await?.ok_or_else(missing)
}

/// GraphQLNodeLoader uses the model's read policy except for Enrollment,
/// where a user can see their own row or the course roster.
pub(super) async fn membership_visible(req: &super::GqlRequest, kind: &str, id: i64) -> Result<bool, crate::api::Fallback> {
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, UserId};
    let viewer = UserId(req.user_id);
    let mut scope = GroupScope { users: vec![viewer], ..Default::default() };
    match kind {
        "Account" => scope.accounts.push(AccountId(id)),
        "Group" => scope.groups.push(id),
        "Enrollment" => scope.enrollments.push(id),
        "Section" => scope.course_sections.push(id),
        _ => unreachable!(),
    }
    let mut perm = crate::routes::accounts::Perm::load(&req.call, &scope).await?;
    perm.ask(|p| {
        let groups = &p.facts.group_facts;
        let user = req.viewer_id().map(UserId);
        match kind {
            "Account" => p.facts.accounts.get(&AccountId(id)).map(|a| p.grants(a, user, "read")),
            "Group" => groups.groups.get(&id).map(|g| p.grants(g, user, "read")),
            "Section" => groups.course_sections.get(&id).map(|s| p.grants(s, user, "read")),
            "Enrollment" => groups.enrollments.get(&id).map(|e| {
                e.user == viewer || p.facts.courses.get(&e.course).is_some_and(|c| p.grants(c, user, "read_roster"))
            }),
            _ => unreachable!(),
        }
    }).await?.map_or_else(|| {
        if kind == "Enrollment" { Err(crate::api::Fallback::nil_method("course_id")) } else { Ok(false) }
    }, Ok)
}

async fn file_visible(req: &super::GqlRequest, kind: &str, id: i64) -> Result<bool, crate::api::Fallback> {
    use canvas_policy::files_facts::FilesScope;
    use canvas_policy::ids::UserId;
    let mut scope = FilesScope::default();
    if kind == "File" {
        scope.attachments.push(id);
    } else {
        scope.folders.push(id);
    }
    let mut perm = crate::routes::files::FilePerm::load(&req.call, scope).await?;
    let viewer = req.viewer_id().map(UserId);
    if kind == "File" {
        perm.ask(|p| p.facts.files.attachments.get(&id).map(|a| a.file_state != "deleted" && p.grants(a, viewer, "read")))
            .await?.ok_or_else(|| crate::api::Fallback::nil_method("deleted?"))
    } else {
        perm.ask(|p| p.facts.files.folders.get(&id).is_some_and(|f| p.grants(f, viewer, "read"))).await
    }
}

pub(super) async fn node_key<'a>(
    req: &super::GqlRequest, kind: &'a str, raw: &str,
) -> Result<(&'a str, i64), crate::api::Fallback> {
    use crate::api::{Fallback, find::NO_ROW};
    let pool = req.call.ctx.app.db.default_pool();
    if matches!(kind, "InternalSetting" | "InternalSettingByName") {
        if !super::node_context::setting_access(req).await? {
            return Ok(("InternalSetting", NO_ROW));
        }
        if kind == "InternalSettingByName" {
            let id = canvas_db::graphql_rows::setting_id(pool, raw).await.map_err(super::raised::db_err)?;
            return Ok(("InternalSetting", id.unwrap_or(NO_ROW)));
        }
    }
    if kind == "MyInboxSettings" {
        if let Some(row) = super::node_context::preferences(req, raw).await? {
            return Err(super::node_context::unresolved_inbox(&row));
        }
        return Ok((kind, NO_ROW));
    }
    if let Some(name) = kind.strip_suffix("BySis") {
        let key = canvas_db::graphql_rows::node_by_sis(pool, req.call.ctx.domain_root_account.id, name, raw)
            .await.map_err(super::raised::db_err)?;
        return Ok((name, key.unwrap_or(NO_ROW)));
    }
    // Relay IDs decode to strings. The internal composite loaders take
    // hashes only when invoked by a typed root.
    let key = match kind {
        "AbstractAssignment" => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        "SubmissionByAssignmentAndUser" | "SubmissionByAssignmentAndAnonymousId" =>
            return Err(Fallback::raised("NoMethodError", "undefined method 'fetch' for an instance of String".into())),
        "MediaObject" => canvas_db::graphql_grading::media_object_by_media_id(pool, raw).await.map_err(super::raised::db_err)?.map(|row| row.0),
        _ => loader_id(req, raw, kind).await?,
    };
    if kind == "SubAssignment" {
        let Some(id) = key else { return Ok(("Assignment", NO_ROW)) };
        let found = canvas_db::graphql_rows::cast_id_exists(pool, kind, id).await.map_err(super::raised::db_err)?;
        return Ok(("Assignment", if found { id } else { NO_ROW }));
    }
    Ok((kind, key.unwrap_or(NO_ROW)))
}

/// A node outside the inline fragment still has to load and authorize.
/// Only the Apollo document selects __typename outside that fragment.
pub(super) async fn other_node(
    req: &super::GqlRequest,
    kind: &str,
    id: i64,
    with_typename: bool,
) -> Result<Value, crate::api::Fallback> {
    use super::raised::db_err;
    let pool = req.call.ctx.app.db.default_pool();
    let visible = match kind {
        "Account" | "Group" | "Section" | "Enrollment" => membership_visible(req, kind, id).await?,
        "ModuleItem" => super::node_context::module_item(req, id).await?,
        "Quiz" => super::node_context::quiz(req, id, false).await?,
        "Page" => super::node_context::page(req, id).await?,
        "Rubric" => super::node_context::rubric(req, id).await?,
        "DiscussionEntry" => super::node_context::entry(req, id).await?,
        "GradingPeriod" | "GradingPeriodGroup" => super::node_context::grading(req, kind, id).await?,
        "MediaObject" => id != crate::api::find::NO_ROW,
        "InstitutionalTag" | "InstitutionalTagCategory" | "InstitutionalTagAssociation" => super::node_context::tag(req, kind, id).await?,
        "MyInboxSettings" => false, // feature disabled, enabled lookup resolves in node_key
        "InternalSetting" | "AccountNotification" => canvas_db::graphql_rows::cast_id_exists(pool, kind, id).await.map_err(db_err)?,
        "GroupSet" | "Term" | "AssignmentGroup" | "ModuleProgression" | "LearningOutcome"
        | "PostPolicy" | "ScheduledPost" | "UsageRights" | "Progress" | "AllocationRule"
        | "OutcomeFriendlyDescriptionType" | "OutcomeProficiency" | "OutcomeCalculationMethod"
        | "CommentBankItem" | "CustomGradeStatus" | "StandardGradeStatus" => super::node_context::visible(req, kind, id).await?,
        "File" | "Folder" => file_visible(req, kind, id).await?,
        "Conversation" => canvas_db::inbox_store::conversation_participant_user_ids(pool, id)
            .await.map_err(db_err)?.contains(&req.user_id),
        "LearningOutcomeGroup" => match canvas_db::graphql_inbox_outcomes::find_outcome_group_by_id(pool, id).await.map_err(db_err)? {
            Some(group) => super::ops_inbox_outcomes::authorize_outcome_group_read(req, &group).await?,
            None => false,
        },
        "Submission" => {
            let Some(sub) = canvas_db::graphql_reads::student_submission(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            let Some(a) = canvas_db::graphql_reads::student_assignment(pool, sub.assignment_id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            a.context_type == "Course" && super::ops_reads::submission_rights(req, a.context_id, a.id, &sub).await?.0
        }
        "Course" => super::ops_reads::course_rights_pair(req, id, "read", "read_as_admin").await?.0,
        "User" => super::ops_reads::legacy_user_visible(req, id).await?,
        "Assignment" | "PeerReviewSubAssignment" => match canvas_db::graphql_reads::student_assignment(pool, id).await.map_err(db_err)? {
            Some(a) if kind == "PeerReviewSubAssignment" => {
                a.kind.as_deref() == Some(kind)
                    && crate::routes::quizzes::common::feature_enabled(&req.call, canvas_db::feature_flags::ContextRef::Course(a.context_id), "peer_review_allocation_and_grading").await?
                    && super::ops_reads::assignment_can_read(req, &a).await?.0
            }
            Some(a) => super::ops_reads::assignment_can_read(req, &a).await?.0,
            None => false,
        },
        "Discussion" => {
            let topic = canvas_db::graphql_discussions::find_topic(pool, id)
                .await.map_err(db_err)?.ok_or_else(missing_discussion)?;
            topic.workflow_state != "deleted"
                && super::ops_discussions::topic_node_rights(req, &topic).await?.1
        }
        "Module" => super::ops_modules::readable_module(req, id).await?.is_some(),
        _ => return Err(crate::api::Fallback::raised("GraphQLNodeLoader::UnsupportedTypeError", format!("don't know how to load {kind}"))),
    };
    let node = if !visible { Value::Null } else if with_typename || req.projected_fields.is_some() { json!({"__typename": kind}) } else { json!({}) };
    Ok(node)
}

/// The row id `key: node(id: raw)` loads (`CanvasSchema.object_from_id`)
/// in a document that reads it only as `... on <expected>`: `Ok(None)`
/// where the field is null, else Rails' answer for an id that isn't
/// base64 (`Invalid input` on the field) or names a type
/// `GraphQLNodeLoader` doesn't know (a 500).
pub async fn node_id(req: &super::GqlRequest, raw: &str, expected: &str, key: &str, with_typename: bool) -> Result<Option<i64>, super::Outcome> {
    use crate::api::Fallback;
    if relay_id_invalid_input(raw) {
        return Err(path_invalid_input(req, &[key], raw));
    }
    if relay_id_unsupported_type(raw) {
        let ty = relay_id_type(raw).unwrap_or_default();
        return Err(Err(Fallback::after_write(crate::after_write::RubyError {
            class: "GraphQLNodeLoader::UnsupportedTypeError",
            message: format!("don't know how to load {}", String::from_utf8_lossy(&ty)),
        })));
    }
    let Some(bytes) = decode_relay_bytes(raw) else {
        return Err(path_invalid_input(req, &[key], raw));
    };
    let mut parts = bytes.splitn(2, |b| *b == b'-');
    let kind = parts.next().unwrap_or_default();
    if kind != expected.as_bytes() {
        let kind = String::from_utf8_lossy(kind);
        let id = std::str::from_utf8(parts.next().unwrap_or_default()).unwrap_or_default();
        let (kind, id) = node_key(req, &kind, id).await.map_err(Err)?;
        let node = other_node(req, kind, id, with_typename).await.map_err(Err)?;
        return Err(Ok(req.call.json(json!({"data": {key: node}}))));
    }
    match parts.next() {
        None => Ok(None),
        Some(id) => match std::str::from_utf8(id) {
            Ok(text) => loader_id(req, text, expected).await.map_err(Err),
            Err(_) => Ok(None),
        },
    }
}

pub fn field_invalid_input(doc: &str, field: &str, relay_id: &str) -> Value {
    let error = invalid_input_error(doc, &[field], relay_id);
    json!({"errors": [error], "data": {field: null}})
}

/// `Base64Encoder.decode`'s `"Invalid input: #{encoded_text.inspect}"`.
pub fn invalid_input_message(relay_id: &str) -> Option<String> {
    Some(format!("Invalid input: {}", ruby_inspect(relay_id)?))
}

pub fn ruby_inspect(s: &str) -> Option<String> {
    Some(crate::api::raised::ruby_inspect_str(s))
}

/// What `GraphQLHelpers.relay_or_legacy_id_prepare_func(expected)` gives a
/// resolver for one id. graphql-ruby doesn't stop on a returned error: the
/// resolver gets it as the argument's value, and what happens next is the
/// resolver's own (`Record not found`, null, a 500).
#[derive(Debug, PartialEq)]
pub enum Prepared {
    /// The id text: a legacy id as given (`/\A\d+\Z/`, so `012` and `12\n`
    /// too), or a relay id's decoded id (`""` for `"Course-"`).
    Id(String),
    /// `InvalidIDError`: a relay id of another type, or of no id. The value
    /// is a `GraphQL::ExecutionError` "expected an id for <type>".
    WrongType,
    /// Not base64: `Base64Encoder.decode` raises `Invalid input` on the field.
    InvalidInput,
}

/// A resolver's Integer#/ by zero: Rails' 500.
pub fn ruby_zero_division() -> crate::api::Fallback {
    crate::api::Fallback::after_write(crate::after_write::RubyError {
        class: "ZeroDivisionError",
        message: "divided by 0".into(),
    })
}

/// A list argument whose prepare gave [`Prepared::WrongType`]: graphql-ruby's
/// argument authorization (`Argument#authorized_as_type?`) calls `each` on
/// the error before any resolver runs, a Rails 500.
pub fn prepared_list_error() -> crate::api::Fallback {
    crate::api::Fallback::after_write(crate::after_write::RubyError {
        class: "NoMethodError",
        message: "undefined method 'each' for an instance of GraphQL::ExecutionError".into(),
    })
}

/// [`prepare_relay_or_legacy_id`] for an argument of root field `field`: the
/// id text, `None` for the prepare's error value (which `find` raises
/// `RecordNotFound` on and `find_by` finds nothing for), or Rails' answer
/// for an id that isn't base64.
pub fn prepared_root_id(
    req: &super::GqlRequest,
    raw: &str,
    expected: &str,
    field: &str,
) -> Result<Option<String>, super::Outcome> {
    match prepare_relay_or_legacy_id(raw, expected) {
        Prepared::Id(s) => Ok(Some(s)),
        Prepared::WrongType => Ok(None),
        Prepared::InvalidInput => Err(path_invalid_input(req, &[field], raw)),
    }
}

/// [`prepared_root_id`] for a resolver that loads the row with `find`
/// (`RecordNotFound` on the error value too); [`NO_ROW`] finds nothing.
///
/// [`NO_ROW`]: crate::api::find::NO_ROW
pub fn prepared_find_id(
    req: &super::GqlRequest,
    raw: &str,
    expected: &str,
    field: &str,
) -> Result<i64, super::Outcome> {
    use crate::api::find::{NO_ROW, find_id};
    match prepared_root_id(req, raw, expected, field)? {
        Some(t) => Ok(find_id(&t).map_err(Err)?.unwrap_or(NO_ROW)),
        None => Ok(NO_ROW),
    }
}

/// [`Prepared`] for `raw`.
pub fn prepare_relay_or_legacy_id(raw: &str, expected: &str) -> Prepared {
    let legacy = raw.strip_suffix('\n').unwrap_or(raw);
    if !legacy.is_empty() && legacy.bytes().all(|b| b.is_ascii_digit()) {
        return Prepared::Id(raw.to_string());
    }
    let Some(bytes) = decode_relay_bytes(raw) else { return Prepared::InvalidInput };
    let mut parts = bytes.splitn(2, |b| *b == b'-');
    match (parts.next(), parts.next()) {
        (Some(ty), Some(id)) if ty == expected.as_bytes() => Prepared::Id(String::from_utf8_lossy(id).into_owned()),
        _ => Prepared::WrongType,
    }
}

/// What `GraphQLHelpers.parse_relay_or_legacy_id(id, type)` gives a
/// `course(id:)`-style root field.
#[derive(Debug, PartialEq)]
pub enum IdArg {
    Id(i64),
    /// A relay id of another type, or of no id: the field is null.
    Null,
    /// Not base64: `Invalid input` on the field.
    InvalidInput,
}

/// `None` for an id Rust can't tell about. Probed on Rails 12-04 (slot 3):
/// a legacy id is `/\A\d+\Z/` (so `"12\n"` is one); anything else is a
/// relay id whose decoded id goes to `Loaders::IDLoader` ([`loader_id`]).
pub fn id_arg(raw: &str, expected_type: &str) -> Option<IdArg> {
    match prepare_relay_or_legacy_id(raw, expected_type) {
        Prepared::Id(text) => match loader_key(&text).ok()? {
            LoaderKey::Exact(id) => Some(id.map_or(IdArg::Null, IdArg::Id)),
            LoaderKey::Cast(_) => None,
        },
        Prepared::WrongType => Some(IdArg::Null),
        Prepared::InvalidInput => Some(IdArg::InvalidInput),
    }
}

#[derive(Debug, PartialEq)]
enum LoaderKey {
    Exact(Option<i64>),
    Cast(i64),
}

fn loader_key(raw: &str) -> Result<LoaderKey, crate::api::Fallback> {
    use crate::api::find::{find_id, where_id};
    Ok(match find_id(raw)? {
        Some(id) => LoaderKey::Exact(Some(id)),
        None => where_id(raw).map_or(LoaderKey::Exact(None), LoaderKey::Cast),
    })
}

/// The row `Loaders::IDLoader` loads for a raw id (`legacyNode(_id:)`, the
/// id inside a relay id); `Ok(None)` loads nil, so the field is null. It
/// keys the load by `Shard.global_id_for(raw)` and queries `where(id: raw)`.
/// Probed on Rails 12-04 (slot 3):
/// - `find`'s forms (`12`, `012`, `12\n`, `0~12`) load row 12; `1~12` is a
///   full id no row has; `-12` loads nil.
/// - Other strings load nil, unless `where(id:)` casts them to an id
///   (`12abc`, ` 12`): a row found that way is fulfilled under its own id,
///   not the key, and graphql-batch raises `KeyError` (a 500).
pub async fn loader_id(
    req: &super::GqlRequest,
    raw: &str,
    kind: &str,
) -> Result<Option<i64>, crate::api::Fallback> {
    match loader_key(raw)? {
        LoaderKey::Exact(id) => Ok(id),
        LoaderKey::Cast(id) => {
            if canvas_db::graphql_rows::cast_id_exists(req.call.ctx.app.db.default_pool(), kind, id)
                .await.map_err(super::raised::db_err)?
            {
                return Err(crate::api::Fallback::raised("KeyError", format!("key not found: {id}")));
            }
            Ok(None)
        }
    }
}

/// [`loader_id`] for `legacyNode(_id: $raw, type: ...)` as the document's
/// only root field: the id, or `{"data":{"legacyNode":null}}`.
pub async fn legacy_node_id(req: &super::GqlRequest, raw: &str, kind: &str) -> Result<i64, super::Outcome> {
    match loader_id(req, raw, kind).await {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(Ok(req.call.json(json!({ "data": { "legacyNode": null } })))),
        Err(f) => Err(Err(f)),
    }
}

/// The id for root field `field` (`course(id: $x)`), or Rails' answer
/// when the id names nothing: `{"data":{field:null}}` or `Invalid input`.
pub async fn root_id_arg(
    req: &super::GqlRequest,
    raw: &str,
    expected_type: &str,
    field: &str,
) -> Result<i64, super::Outcome> {
    let id = match prepare_relay_or_legacy_id(raw, expected_type) {
        Prepared::Id(text) => loader_id(req, &text, expected_type).await.map_err(Err)?,
        Prepared::WrongType => None,
        Prepared::InvalidInput => return Err(path_invalid_input(req, &[field], raw)),
    };
    id.ok_or_else(|| Ok(req.call.json(json!({ "data": { field: null } }))))
}

/// `GraphQLHelpers.parse_relay_or_legacy_id(raw, expected_type)`.
/// Accepts all-ASCII-digit legacy IDs or a Relay global ID of `expected_type`.
pub fn parse_relay_or_legacy_id(raw: &str, expected_type: &str) -> Result<i64, String> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw
            .parse::<i64>()
            .map_err(|_| format!("expected an id for {expected_type}"));
    }
    match decode_relay_id(raw) {
        Some((ty, id)) if ty == expected_type && !id.is_empty() => id
            .parse::<i64>()
            .map_err(|_| format!("expected an id for {expected_type}")),
        _ => Err(format!("expected an id for {expected_type}")),
    }
}

/// `GraphQL::Schema::Base64Encoder.encode((idx + 1).to_s)` (1-based index).
pub fn encode_cursor(one_based_idx: usize) -> String {
    URL_SAFE_NO_PAD.encode(one_based_idx.to_string())
}

/// Decodes a 1-based cursor produced by `graphql-ruby`'s `Base64Encoder`.
pub fn decode_cursor(cursor: &str) -> Option<usize> {
    let trimmed = cursor.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| STANDARD.decode(cursor))
        .ok()?;
    let s = std::str::from_utf8(&bytes).ok()?;
    let n: usize = s.parse().ok()?;
    (n >= 1).then_some(n)
}

/// Result of slicing a full item list with `graphql-ruby` `ArrayConnection` semantics.
pub struct ConnectionSlice<'a, T> {
    /// `(one_based_index, &item)` pairs in order.
    pub edges: Vec<(usize, &'a T)>,
    pub has_next_page: bool,
    pub has_previous_page: bool,
    pub start_cursor: Option<String>,
    pub end_cursor: Option<String>,
}

/// Slices `items` matching `GraphQL::Pagination::ArrayConnection` with
/// `default_page_size` and `max_page_size` (Canvas `GraphQLTuning`).
pub fn paginate_connection<'a, T>(
    items: &'a [T],
    first: Option<i64>,
    after: Option<&str>,
    last: Option<i64>,
    before: Option<&str>,
    max_page_size: usize,
) -> ConnectionSlice<'a, T> {
    let total = items.len();
    // 0-based inclusive start, exclusive end within `items`.
    let mut start: usize = 0;
    let mut end: usize = total;

    let mut had_after = false;
    if let Some(a) = after.filter(|s| !s.is_empty()) {
        if let Some(pos) = decode_cursor(a) {
            had_after = true;
            start = pos.min(total);
        }
    }
    let mut had_before = false;
    if let Some(b) = before.filter(|s| !s.is_empty()) {
        if let Some(pos) = decode_cursor(b) {
            had_before = true;
            // `before` cursor is 1-based index of the item to stop BEFORE.
            end = pos.saturating_sub(1).min(total);
        }
    }
    if start > end {
        start = end;
    }

    let before_slice_start = start;
    let before_slice_end = end;

    let effective_first = first.map(|f| (f.max(0) as usize).min(max_page_size));
    let effective_last = last.map(|l| (l.max(0) as usize).min(max_page_size));

    let (page_start, page_end) = match (effective_first, effective_last) {
        (Some(f), None) => (start, (start + f).min(end)),
        (None, Some(l)) => (end.saturating_sub(l).max(start), end),
        (Some(f), Some(l)) => {
            let e = (start + f).min(end);
            (e.saturating_sub(l).max(start), e)
        }
        (None, None) => {
            // `default_page_size` applies when neither `first` nor `last` is provided.
            (start, (start + DEFAULT_PAGE_SIZE.min(max_page_size)).min(end))
        }
    };

    let has_next_page = if effective_first.is_some() || effective_last.is_none() {
        page_end < before_slice_end
    } else {
        had_before && before_slice_end < total
    };
    let has_previous_page = if effective_last.is_some() {
        page_start > before_slice_start
    } else {
        had_after && before_slice_start > 0
    };

    let edges: Vec<(usize, &'a T)> = items[page_start..page_end]
        .iter()
        .enumerate()
        .map(|(offset, item)| (page_start + offset + 1, item))
        .collect();
    let start_cursor = edges.first().map(|(idx, _)| encode_cursor(*idx));
    let end_cursor = edges.last().map(|(idx, _)| encode_cursor(*idx));

    ConnectionSlice {
        edges,
        has_next_page,
        has_previous_page,
        start_cursor,
        end_cursor,
    }
}

/// Runs a request's resolvers in its `Time.zone`.
pub async fn with_time_zone<F: std::future::Future>(zone: crate::routes::calendar::tz::CalTz, f: F) -> F::Output {
    TIME_ZONE.scope(zone, f).await
}

/// Runs `f` with `Canvas::LockExplanation` dates in the request's
/// `Time.zone` (UTC outside a request).
pub fn in_request_zone<R>(f: impl FnOnce() -> R) -> R {
    match TIME_ZONE.try_with(crate::time_parse::to_local) {
        Ok(to_local) => canvas_serializers::locked_for::in_zone(to_local, f),
        Err(_) => f(),
    }
}

/// Wraps a `data` object in `{"data": ...}`.
pub fn data_response(data: Map<String, Value>) -> Value {
    let mut root = Map::new();
    root.insert("data".into(), Value::Object(data));
    Value::Object(root)
}

/// Formats a `graphql-ruby` top-level execution error with `data`.
pub fn execution_error_response(
    message: &str,
    line: usize,
    column: usize,
    path: &[&str],
    data: Map<String, Value>,
) -> Value {
    let mut root = Map::new();
    let mut err = Map::new();
    err.insert("message".into(), Value::String(message.to_string()));
    err.insert(
        "locations".into(),
        json!([{ "line": line, "column": column }]),
    );
    err.insert(
        "path".into(),
        Value::Array(path.iter().map(|s| Value::String((*s).to_string())).collect()),
    );
    root.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    root.insert("data".into(), Value::Object(data));
    Value::Object(root)
}

/// Helper to read a string variable (also accepting JSON integers coerced to GraphQL `ID`).
pub fn var_id(vars: &Map<String, Value>, key: &str) -> Option<String> {
    match vars.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `ID.coerce_input` on a coerced item: a string, or an integer's digits.
pub fn id_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

pub fn var_str<'a>(vars: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    vars.get(key).and_then(|v| v.as_str())
}

pub fn var_i64(vars: &Map<String, Value>, key: &str) -> Option<i64> {
    vars.get(key).and_then(|v| v.as_i64())
}

#[allow(dead_code)]
pub fn var_bool(vars: &Map<String, Value>, key: &str) -> Option<bool> {
    vars.get(key).and_then(|v| v.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_input_matches_ruby_urlsafe_decode64() {
        assert!(relay_id_invalid_input("4"));
        assert_eq!(decode_relay_id("VXNlci0yNjU4Ng"), Some(("User".into(), "26586".into())));
        assert_eq!(relay_id_type("VXNlci0yNjU4Ng"), Some(b"User".to_vec()));
        assert_eq!(list_id("VXNlci0yNjU4Ng", "User"), ListId::Id(26586));
        assert_eq!(list_id(&encode_relay_id("Course", "12extra"), "Course"), ListId::Id(12));
        assert!(relay_id_invalid_input("VXNlci0yNjU4Ng="));
        assert!(!relay_id_invalid_input("U3VibWlzc2lvbi00"));
        assert!(!relay_id_invalid_input("Q291cnNlLTEyMw=="));
        assert!(relay_id_invalid_input("44"));
        assert!(!relay_id_invalid_input("4A"));
        assert!(relay_id_unsupported_type("1282"));
        // Rails 12-04 (slot 9): assignment(id:) with these ids.
        assert_eq!(id_arg("12", "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg("abc", "Assignment"), Some(IdArg::Null));
        assert_eq!(id_arg("1.5", "Assignment"), Some(IdArg::InvalidInput));
        assert_eq!(id_arg("12abc", "Assignment"), Some(IdArg::InvalidInput));
        assert_eq!(id_arg("-1", "Assignment"), Some(IdArg::InvalidInput));
        assert_eq!(id_arg("QXNzaWdubWVudC0xMg==", "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg("QXNzaWdubWVudC0xMg==", "Course"), Some(IdArg::Null));
        // Rails 12-04 (slot 3): odd legacy ids and odd ids inside a relay id.
        let relay = |id: &str| STANDARD.encode(format!("Assignment-{id}"));
        assert_eq!(id_arg("12\n", "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg("012", "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg(&relay("0~12"), "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg(&relay("012"), "Assignment"), Some(IdArg::Id(12)));
        assert_eq!(id_arg(&relay("1~12"), "Assignment"), Some(IdArg::Id(10000000000012)));
        assert_eq!(id_arg(&relay("-12"), "Assignment"), Some(IdArg::Null));
        assert_eq!(id_arg(&relay("abc"), "Assignment"), Some(IdArg::Null));
        assert_eq!(id_arg(&relay("12abc"), "Assignment"), None);
        assert_eq!(id_arg(&relay(" 12"), "Assignment"), None);
        assert_eq!(loader_key("12\n").ok(), Some(LoaderKey::Exact(Some(12))));
        assert_eq!(loader_key("-12").ok(), Some(LoaderKey::Exact(None)));
        assert_eq!(loader_key("12abc").ok(), Some(LoaderKey::Cast(12)));
        assert!(!relay_id_unsupported_type("U3VibWlzc2lvbi00"));
        assert_eq!(relay_id_type("U3VibWlzc2lvbi00").as_deref(), Some(&b"Submission"[..]));
        let r = field_invalid_input("query Q($id: ID!) {\n  node(id: $id) { id }\n}", "node", "4");
        assert_eq!(error_at("query Q { course { id } }", &["course", "name"], "oops"),
                   json!({"message": "oops", "path": ["course", "name"]}));
        let aliased = field_invalid_input("query Q($id: ID!) {\n  n: node(id: $id) { id }\n}", "n", "4");
        assert_eq!(aliased["errors"][0]["path"], json!(["n"]));
        assert_eq!(aliased["errors"][0]["locations"], json!([{"line": 2, "column": 3}]));
        assert_eq!(
            r.to_string(),
            r#"{"errors":[{"message":"Invalid input: \"4\"","locations":[{"line":2,"column":3}],"path":["node"]}],"data":{"node":null}}"#
        );
    }

    #[test]
    fn relay_ids_match_graphql_ruby() {
        assert_eq!(encode_relay_id("Course", 123), "Q291cnNlLTEyMw==");
        assert_eq!(encode_relay_id("Module", 456), "TW9kdWxlLTQ1Ng==");
        assert_eq!(encode_relay_id("ModuleItem", 789), "TW9kdWxlSXRlbS03ODk=");
        assert_eq!(
            decode_relay_id("Q291cnNlLTEyMw=="),
            Some(("Course".into(), "123".into()))
        );
        assert_eq!(parse_relay_or_legacy_id("123", "Course"), Ok(123));
        assert_eq!(
            parse_relay_or_legacy_id("Q291cnNlLTEyMw==", "Course"),
            Ok(123)
        );
        assert!(parse_relay_or_legacy_id("TW9kdWxlLTQ1Ng==", "Course").is_err());
    }

    #[test]
    fn cursors_and_pagination_match_graphql_ruby() {
        assert_eq!(encode_cursor(1), "MQ");
        assert_eq!(encode_cursor(2), "Mg");
        assert_eq!(encode_cursor(3), "Mw");
        assert_eq!(decode_cursor("MQ"), Some(1));
        assert_eq!(decode_cursor("Mg"), Some(2));

        let items = vec![10, 20, 30];
        let p = paginate_connection(&items, Some(2), None, None, None, 100);
        assert_eq!(p.edges, vec![(1, &10), (2, &20)]);
        assert!(p.has_next_page);
        assert!(!p.has_previous_page);
        assert_eq!(p.start_cursor.as_deref(), Some("MQ"));
        assert_eq!(p.end_cursor.as_deref(), Some("Mg"));

        let p2 = paginate_connection(&items, Some(2), Some("Mg"), None, None, 100);
        assert_eq!(p2.edges, vec![(3, &30)]);
        assert!(!p2.has_next_page);
        assert!(p2.has_previous_page);
        assert_eq!(p2.start_cursor.as_deref(), Some("Mw"));
        assert_eq!(p2.end_cursor.as_deref(), Some("Mw"));

        let p0 = paginate_connection(&items, Some(0), None, None, None, 100);
        assert!(p0.edges.is_empty());
        assert!(p0.has_next_page);
        assert_eq!(p0.end_cursor, None);
    }
}

/// `Course::ADMIN_TYPES`.
const ADMIN_ENROLLMENT_TYPES: &[&str] = &["TeacherEnrollment", "TaEnrollment", "DesignerEnrollment"];

/// `Course#enrollment_visibility_level_for(user)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityLevel {
    Full,
    Limited,
    Sections,
    SectionsLimited,
    Restricted,
}

/// What `Course#apply_enrollment_visibility(scope, user)` keeps of a course's
/// enrollments, from the viewer's `section_visibilities_for`.
#[derive(Clone, Debug)]
pub struct EnrollmentVisibility {
    pub level: VisibilityLevel,
    viewer: i64,
    sections: Vec<i64>,
    associated: Vec<i64>,
    student_view: bool,
}

impl EnrollmentVisibility {
    /// `has_read_roster` is `grants_right?(user, :read_roster)`; `has_admin`
    /// is `grants_any_right?(user, :read_as_admin, :view_all_grades,
    /// :manage_grades, :manage_students, :allow_course_admin_actions)`.
    pub async fn load(
        pool: &canvas_db::PgPool,
        course_id: i64,
        viewer: i64,
        has_read_roster: bool,
        has_admin: bool,
    ) -> Result<Self, crate::api::Fallback> {
        let vis = canvas_db::graphql_rows::section_visibilities(pool, course_id, viewer)
            .await
            .map_err(super::raised::db_err)?;
        let limited = !vis.is_empty() && vis.iter().all(|v| v.limit_privileges_to_course_section);
        let level = match (has_read_roster || has_admin, limited, has_admin) {
            (false, _, _) => VisibilityLevel::Restricted,
            (true, true, true) => VisibilityLevel::Sections,
            (true, true, false) => VisibilityLevel::SectionsLimited,
            (true, false, true) => VisibilityLevel::Full,
            (true, false, false) => VisibilityLevel::Limited,
        };
        let student_view = level == VisibilityLevel::Full
            || vis.iter().any(|v| {
                ADMIN_ENROLLMENT_TYPES.contains(&v.enrollment_type.as_str()) || v.enrollment_type == "StudentViewEnrollment"
            });
        Ok(Self {
            level,
            viewer,
            sections: vis.iter().map(|v| v.course_section_id).collect(),
            associated: vis.iter().filter_map(|v| v.associated_user_id).collect(),
            student_view,
        })
    }

    /// `Loaders::CourseVisibleStudentUserIdsLoader`:
    /// `apply_enrollment_visibility(course.all_student_enrollments, user)`'s
    /// user ids (one per enrollment, as `pluck` returns them).
    pub async fn visible_student_user_ids(&self, pool: &canvas_db::PgPool, course_id: i64) -> Result<Vec<i64>, crate::api::Fallback> {
        Ok(canvas_db::graphql_rows::course_all_student_enrollments(pool, course_id)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .filter(|(user, section, ty)| self.admits(*section, ty, true, *user))
            .map(|(user, _, _)| user)
            .collect())
    }

    /// The sections `apply_enrollment_visibility` limits student
    /// enrollments to (`None`: every section).
    pub fn student_sections(&self) -> Option<&[i64]> {
        match self.level {
            VisibilityLevel::Sections | VisibilityLevel::SectionsLimited => Some(&self.sections),
            _ => None,
        }
    }

    /// Whether the scope keeps a `StudentViewEnrollment`.
    pub fn sees_student_view(&self) -> bool {
        self.student_view
    }

    /// Whether `users_visible_to(user, include_inactive: true)`
    /// (`apply_enrollment_visibilities_internal` over `all_current_users`,
    /// or `current_users` below `:full`/`:sections`) keeps an enrollment of
    /// `all_current_enrollments`.
    pub fn user_scope_admits(&self, section_id: i64, enrollment_type: &str, workflow_state: &str, user_id: i64) -> bool {
        if workflow_state == "inactive" && !matches!(self.level, VisibilityLevel::Full | VisibilityLevel::Sections) {
            return false;
        }
        self.internal_admits(section_id, enrollment_type, user_id)
    }

    /// `apply_enrollment_visibilities_internal`'s level clause (also
    /// `enrollments_visible_to`'s).
    pub fn internal_admits(&self, section_id: i64, enrollment_type: &str, user_id: i64) -> bool {
        const LIMITED: &[&str] = &["StudentEnrollment", "TeacherEnrollment", "TaEnrollment", "StudentViewEnrollment"];
        match self.level {
            VisibilityLevel::Full => true,
            VisibilityLevel::Sections => self.sections.contains(&section_id),
            VisibilityLevel::Restricted => user_id == self.viewer || self.associated.contains(&user_id),
            VisibilityLevel::Limited => LIMITED.contains(&enrollment_type),
            VisibilityLevel::SectionsLimited => self.sections.contains(&section_id) && LIMITED.contains(&enrollment_type),
        }
    }

    /// Whether `apply_enrollment_visibility` (no `include:`) keeps an
    /// enrollment.
    pub fn admits(&self, section_id: i64, enrollment_type: &str, limit_privileges: bool, user_id: i64) -> bool {
        if enrollment_type == "StudentViewEnrollment" && !self.student_view {
            return false;
        }
        match self.level {
            VisibilityLevel::Full | VisibilityLevel::Limited => true,
            VisibilityLevel::Sections | VisibilityLevel::SectionsLimited => {
                self.sections.contains(&section_id)
                    || (!limit_privileges && ADMIN_ENROLLMENT_TYPES.contains(&enrollment_type))
            }
            VisibilityLevel::Restricted => user_id == self.viewer || self.associated.contains(&user_id),
        }
    }
}

/// `GraphQLNodeLoader.load("User", id)` for a row that exists: whether the
/// viewer gets the node (`read_full_profile`, `read`, themselves, or a shared
/// course where they can `read_roster` and `enrollments_visible_to`
/// (concluded included) has the user).
pub async fn user_node_visible(req: &super::GqlRequest, user_id: i64) -> Result<bool, crate::api::Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    if user_id == req.user_id {
        return Ok(true);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let shared = canvas_db::graphql_rows::shared_enrollment_course_ids(pool, user_id, req.user_id)
        .await
        .map_err(super::raised::db_err)?;
    let scope = GroupScope {
        users: vec![me, UserId(user_id)],
        courses: shared.iter().copied().map(CourseId).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(super::raised::db_err)?;
    let env = super::flag_env(&req.call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (readable, rights) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let readable = facts
                .users
                .get(&UserId(user_id))
                .is_some_and(|u| p.grants(u, Some(me), "read_full_profile") || p.grants(u, Some(me), "read"));
            let rights: Vec<(i64, bool, bool)> = shared
                .iter()
                .filter_map(|cid| {
                    let c = facts.courses.get(&CourseId(*cid))?;
                    let admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                        .iter()
                        .any(|r| p.grants(c, Some(me), r));
                    Some((*cid, p.grants(c, Some(me), "read_roster"), admin))
                })
                .collect();
            (readable, rights)
        })
        .await
        .map_err(super::raised::db_err)?;
    if readable {
        return Ok(true);
    }
    for (course_id, read_roster, admin) in rights {
        if !read_roster {
            continue;
        }
        let vis = EnrollmentVisibility::load(pool, course_id, req.user_id, read_roster, admin).await?;
        let enrollments = canvas_db::graphql_rows::user_course_enrollment_sections(pool, course_id, user_id)
            .await
            .map_err(super::raised::db_err)?;
        if enrollments.iter().any(|(section, ty)| vis.internal_admits(*section, ty, user_id)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `ObserverEnrollmentsHelper#selected_observed_student_from_cookie`:
/// picks the observed student named by cookie `k5_observed_user_for_<viewer>`
/// if present in `observed_students`, otherwise the first observed student.
pub fn selected_observed_student(
    cookie_header: Option<&str>,
    viewer_id: i64,
    observed_students: &[i64],
) -> Option<i64> {
    if observed_students.is_empty() {
        return None;
    }
    if let Some(raw_cookies) = cookie_header {
        let cname = format!("k5_observed_user_for_{viewer_id}");
        for pair in raw_cookies.split(';') {
            let pair = pair.trim();
            if let Some((k, v)) = pair.split_once('=')
                && k.trim() == cname
            {
                let val = v.trim();
                if let Some(&uid) = observed_students.iter().find(|id| id.to_string() == val) {
                    return Some(uid);
                }
            }
        }
    }
    observed_students.first().copied()
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:, use_fallback:)`
/// matching `app/helpers/avatar_helper.rb` and `User#avatar_url`.
pub async fn resolve_avatar_url(
    req: &super::GqlRequest,
    user_id: i64,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    avatar_state: Option<&str>,
    use_fallback: bool,
) -> Result<Option<String>, crate::api::Fallback> {
    use canvas_core::yaml::{self, Value as Yaml};
    use canvas_flags::Target;
    let pool = req.call.ctx.app.db.default_pool();
    let origin = &req.call.origin;
    let domain_root_id = req.call.ctx.domain_root_account.id;
    let default_avatar = use_fallback.then(|| canvas_serializers::avatar::avatar_fallback_url(None, origin));

    let root_layout = canvas_db::accounts::layout(pool, domain_root_id)
        .await
        .map_err(super::raised::db_err)?;
    let avatars_enabled = canvas_serializers::submissions_ext::avatars_service_enabled(
        root_layout
            .as_ref()
            .and_then(|a| a.allowed_services.as_deref()),
    );

    let mut url: Option<String> = if !avatars_enabled {
        default_avatar.clone()
    } else {
        let setting = root_layout
            .as_ref()
            .and_then(|a| a.settings.as_deref())
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| match v {
                Yaml::Hash(pairs) => pairs.into_iter().find_map(|(k, val)| match (k, val) {
                    (Yaml::Str(ks) | Yaml::Symbol(ks), Yaml::Str(vs)) if ks == "avatars" => Some(vs),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or_else(|| "enabled".to_string());

        if setting == "disabled" {
            default_avatar.clone()
        } else {
            let mut chosen: Option<String> = None;
            let allowed_custom = matches!(setting.as_str(), "enabled" | "sis_only")
                || (setting == "enabled_pending" && avatar_state == Some("approved"));
            if allowed_custom
                && let Some(img) = avatar_image_url.filter(|s| !s.is_empty())
            {
                let needs_loc = matches!(avatar_image_source, Some("attachment" | "external"));
                if needs_loc {
                    let roots = canvas_db::users_rows::user_associated_root_account_ids(pool, user_id)
                        .await
                        .map_err(super::raised::db_err)?;
                    let env = super::flag_env(&req.call).await?;
                    let mut faa = false;
                    for rid in roots {
                        let t = Target::account(&env, rid).await.map_err(super::raised::db_err)?;
                        if env.feature_enabled(&t, "file_association_access").await.unwrap_or(false) {
                            faa = true;
                            break;
                        }
                    }
                    if faa {
                        chosen = Some(
                            canvas_serializers::avatar::avatar_location(user_id, img)
                                .unwrap_or_else(|| img.to_string()),
                        );
                    } else {
                        chosen = Some(img.to_string());
                    }
                } else {
                    chosen = Some(img.to_string());
                }
            }
            if chosen.is_none() && avatar_image_source == Some("no_pic") {
                chosen = default_avatar.clone();
            }
            if chosen.is_none() && setting == "enabled" && avatar_image_source == Some("gravatar") {
                let email = canvas_db::graphql_dashboard::user_default_email(pool, user_id)
                    .await
                    .map_err(super::raised::db_err)?;
                chosen = Some(canvas_serializers::avatar::gravatar_url(
                    email.as_deref(),
                    50,
                    None,
                    origin,
                ));
            }
            chosen.or(default_avatar)
        }
    };

    // Strip host for `/images/thumbnails/...` belonging to the same domain root account
    if let Some(ref u) = url
        && let Some(rest) = u.strip_prefix("http://").or_else(|| u.strip_prefix("https://"))
        && let Some((host, path)) = rest.split_once('/')
        && path.starts_with("images/thumbnails/")
    {
        let hosts = canvas_db::auth_admin_rows::active_account_domain_hosts(pool, domain_root_id).await;
        if hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            url = Some(format!("/{path}"));
        }
    }

    if let Some(u) = url.as_mut()
        && !u.is_empty()
        && !u.starts_with("http://")
        && !u.starts_with("https://")
    {
        *u = format!("{origin}{u}");
    }
    Ok(url.filter(|s| !s.is_empty()))
}

/// AbstractAssignment#new_quizzes_anonymous_participants?
pub(super) fn anonymous_participants(settings: Option<&str>) -> bool {
    settings
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.get("new_quizzes")?.get("anonymous_participants").cloned())
        .is_some_and(|v| match v {
            Value::Bool(b) => b,
            Value::String(s) => !matches!(
                s.to_ascii_lowercase().as_str(),
                "" | "0" | "f" | "false" | "off"
            ),
            Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
            _ => false,
        })
}
