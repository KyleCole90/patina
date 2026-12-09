//! Shared GraphQL helpers matching `graphql-ruby` 2.5.23 / `CanvasSchema`:
//! - Relay Global IDs (`GraphQL::Schema::UniqueWithinType` = Base64 standard `"{Type}-{id}"`)
//! - Relay Connection cursors (`GraphQL::Schema::Base64Encoder` = Base64 urlsafe no-pad 1-based index)
//! - Connection slicing (`ArrayConnection` / `ActiveRecordRelationConnection` semantics)
//! - Execution error and mutation validation error JSON shapes
//! - ISO8601 `DateTime` formatting (`Types::DateTimeType`)

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::NaiveDateTime;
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
    let bytes = STANDARD.decode(relay_id).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (ty, id) = decoded.split_once('-')?;
    Some((ty.to_string(), id.to_string()))
}

/// Whether graphql-ruby's `Base64Encoder.decode` raises `Invalid input: "<id>"`
/// on this id: Ruby's `Base64.urlsafe_decode64` (`-_` to `+/`, padded to a
/// multiple of 4 when it has no `=`, then strict) fails.
pub fn relay_id_invalid_input(relay_id: &str) -> bool {
    let mut s: String = relay_id.chars().map(|c| match c { '-' => '+', '_' => '/', c => c }).collect();
    if !s.ends_with('=') && s.len() % 4 != 0 {
        while s.len() % 4 != 0 {
            s.push('=');
        }
    }
    STANDARD.decode(&s).is_err()
}

/// The types `GraphQLNodeLoader.load` knows; any other raises
/// `UnsupportedTypeError` (a 500).
const NODE_LOADER_TYPES: &[&str] = &["Account", "AccountBySis", "AccountNotification", "Course", "CustomGradeStatus", "StandardGradeStatus", "CourseBySis", "Assignment", "SubAssignment", "AbstractAssignment", "PeerReviewSubAssignment", "AssignmentBySis", "Section", "SectionBySis", "User", "Enrollment", "Group", "GroupBySis", "GroupSet", "GroupSetBySis", "GradingPeriod", "GradingPeriodGroup", "InternalSetting", "InternalSettingByName", "MyInboxSettings", "MediaObject", "Module", "ModuleItem", "Page", "PostPolicy", "ScheduledPost", "File", "AssignmentGroup", "AssignmentGroupBySis", "Discussion", "DiscussionEntry", "Quiz", "Submission", "SubmissionByAssignmentAndUser", "SubmissionByAssignmentAndAnonymousId", "Progress", "Rubric", "Term", "TermBySis", "OutcomeCalculationMethod", "OutcomeProficiency", "LearningOutcomeGroup", "Conversation", "LearningOutcome", "Folder", "CommentBankItem", "OutcomeFriendlyDescriptionType", "ModuleProgression", "UsageRights", "AllocationRule", "InstitutionalTag", "InstitutionalTagAssociation", "InstitutionalTagCategory"];

/// The type `CanvasSchema.object_from_id` reads from a base64-valid relay id:
/// the decoded bytes up to the first `-` (all of them without one).
pub fn relay_id_type(relay_id: &str) -> Option<Vec<u8>> {
    let mut s: String = relay_id.chars().map(|c| match c { '-' => '+', '_' => '/', c => c }).collect();
    while !s.ends_with('=') && s.len() % 4 != 0 {
        s.push('=');
    }
    let bytes = STANDARD.decode(&s).ok()?;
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
    use async_graphql_parser::types::{DocumentOperations, Field, Selection};
    fn find<'a>(items: &'a [Positioned<Selection>], name: &str) -> Option<&'a Positioned<Field>> {
        items.iter().find_map(|i| match &i.node {
            Selection::Field(f) if f.node.name.node.as_str() == name || f.node.response_key().node.as_str() == name => {
                Some(f)
            }
            Selection::InlineFragment(fr) => find(&fr.node.selection_set.node.items, name),
            _ => None,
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
        let f = find(items, name)?;
        pos = Some((f.pos.line, f.pos.column));
        items = &f.node.selection_set.node.items;
    }
    pos
}

/// The `Invalid input` error an id argument's prepare raises on the field
/// at `path` (that field is null).
pub fn invalid_input_error(doc: &str, path: &[&str], raw: &str) -> Option<Value> {
    let (line, column) = field_path_pos(doc, path)?;
    Some(json!({"message": invalid_input_message(raw)?, "locations": [{"line": line, "column": column}], "path": path}))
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

/// [`ListId`] for `raw`; an id `where` and `Shard.global_id_for` would
/// read differently goes to Rails.
pub fn list_id(raw: &str, expected: &str) -> Result<ListId, crate::api::Fallback> {
    use crate::api::find::{NO_ROW, find_id, where_id};
    Ok(match prepare_relay_or_legacy_id(raw, expected) {
        Prepared::Id(t) => {
            let id = where_id(&t);
            if find_id(&t).ok().flatten() != id {
                return Err(crate::api::Fallback("graphql: list id read two ways"));
            }
            ListId::Id(id.unwrap_or(NO_ROW))
        }
        Prepared::WrongType => ListId::WrongType,
        Prepared::InvalidInput => ListId::InvalidInput,
    })
}

/// `Invalid input` raised by an id argument's prepare on the field at
/// `path`: that field is null, its parents are objects.
pub fn path_invalid_input(req: &super::GqlRequest, path: &[&str], raw: &str) -> super::Outcome {
    let body = (|| {
        let (line, column) = field_path_pos(&req.raw_query, path)?;
        let (leaf, parents) = path.split_last()?;
        let mut data = Map::new();
        data.insert((*leaf).into(), Value::Null);
        for p in parents.iter().rev() {
            let mut outer = Map::new();
            outer.insert((*p).into(), Value::Object(data));
            data = outer;
        }
        Some(execution_error_response(&invalid_input_message(raw)?, line, column, path, data))
    })();
    body.map(|b| req.call.json(b)).ok_or(crate::api::Fallback("graphql: id argument position"))
}

/// `raise GraphQL::ExecutionError, message` in root field `field`, which is
/// null. In a mutation it also rolls back what the field wrote
/// (`PostgresTimeoutFieldExtension` runs each mutation in a transaction), so
/// answer it before any write.
pub fn root_field_error(req: &super::GqlRequest, field: &str, message: &str) -> super::Outcome {
    let (line, column) =
        root_field_pos(&req.raw_query, field).ok_or(crate::api::Fallback("graphql: error location"))?;
    let mut data = Map::new();
    data.insert(field.into(), Value::Null);
    Ok(req.call.json(execution_error_response(message, line, column, &[field], data)))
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

/// The row id `legacyNode(_id: raw)` loads for a type whose
/// `GraphQLNodeLoader` branch raises `missing` when nothing loads
/// (a relay id, a non-numeric id, an id with no row is checked by the
/// caller): [`missing_discussion`], [`missing_module`].
pub fn node_row_id(raw: &str, missing: fn() -> crate::api::Fallback) -> Result<i64, crate::api::Fallback> {
    loader_id(raw)?.ok_or_else(missing)
}

/// The row id `key: node(id: raw)` loads (`CanvasSchema.object_from_id`)
/// in a document that reads it only as `... on <expected>`: `Ok(None)`
/// where the field is null, else Rails' answer for an id that isn't
/// base64 (`Invalid input` on the field) or names a type
/// `GraphQLNodeLoader` doesn't know (a 500). A row of another known type
/// goes to Rails.
pub fn node_id(req: &super::GqlRequest, raw: &str, expected: &str, key: &str) -> Result<Option<i64>, super::Outcome> {
    use crate::api::Fallback;
    if relay_id_invalid_input(raw) {
        return Err(field_invalid_input(&req.raw_query, key, raw)
            .map(|b| req.call.json(b))
            .ok_or(Fallback("graphql: node position")));
    }
    if relay_id_unsupported_type(raw) {
        let ty = relay_id_type(raw).unwrap_or_default();
        return Err(Err(Fallback::after_write(crate::after_write::RubyError {
            class: "GraphQLNodeLoader::UnsupportedTypeError",
            message: format!("don't know how to load {}", String::from_utf8_lossy(&ty)),
        })));
    }
    let mut s: String = raw.chars().map(|c| match c { '-' => '+', '_' => '/', c => c }).collect();
    while !s.ends_with('=') && s.len() % 4 != 0 {
        s.push('=');
    }
    let bytes = STANDARD.decode(&s).map_err(|_| Err(Fallback("graphql: node id")))?;
    let mut parts = bytes.splitn(2, |b| *b == b'-');
    if parts.next() != Some(expected.as_bytes()) {
        return Err(Err(Fallback("graphql: node of another type")));
    }
    match parts.next() {
        None => Ok(None),
        Some(id) => loader_id(std::str::from_utf8(id).map_err(|_| Err(Fallback("graphql: node id")))?).map_err(Err),
    }
}

/// Whether the request's own document selects a field named `name`
/// anywhere (fragments too): always for a known document; for a
/// projection ([`super::GqlRequest::incoming_query`]), only if it names
/// it. A field under `@skip`/`@include` goes to Rails.
pub fn selects_field(req: &super::GqlRequest, name: &str) -> Result<bool, crate::api::Fallback> {
    use async_graphql_parser::Positioned;
    use async_graphql_parser::types::{DocumentOperations, Selection, SelectionSet};
    fn walk(set: &Positioned<SelectionSet>, name: &str, found: &mut bool, directive: &mut bool) {
        for item in &set.node.items {
            match &item.node {
                Selection::Field(f) => {
                    if f.node.name.node.as_str() == name {
                        *found = true;
                        *directive |= !f.node.directives.is_empty();
                    }
                    walk(&f.node.selection_set, name, found, directive);
                }
                Selection::InlineFragment(fr) => walk(&fr.node.selection_set, name, found, directive),
                Selection::FragmentSpread(_) => {}
            }
        }
    }
    let Some(incoming) = req.incoming_query.as_deref() else {
        return Ok(true);
    };
    let doc = async_graphql_parser::parse_query(incoming).map_err(|_| crate::api::Fallback("graphql: projection parse"))?;
    let (mut found, mut directive) = (false, false);
    match &doc.operations {
        DocumentOperations::Single(op) => walk(&op.node.selection_set, name, &mut found, &mut directive),
        DocumentOperations::Multiple(ops) => {
            for op in ops.values() {
                walk(&op.node.selection_set, name, &mut found, &mut directive);
            }
        }
    }
    for fr in doc.fragments.values() {
        walk(&fr.node.selection_set, name, &mut found, &mut directive);
    }
    if directive {
        return Err(crate::api::Fallback("graphql: projected field under a directive"));
    }
    Ok(found)
}

/// graphql-ruby's `Invalid input` error on root field `field`, which is null.
pub fn field_invalid_input(doc: &str, field: &str, relay_id: &str) -> Option<Value> {
    let (line, column) = root_field_pos(doc, field)?;
    let mut data = Map::new();
    data.insert(field.into(), Value::Null);
    Some(execution_error_response(&invalid_input_message(relay_id)?, line, column, &[field], data))
}

/// `Base64Encoder.decode`'s `"Invalid input: #{encoded_text.inspect}"`.
pub fn invalid_input_message(relay_id: &str) -> Option<String> {
    Some(format!("Invalid input: {}", ruby_inspect(relay_id)?))
}

/// `String#inspect` for printable ASCII; `None` for anything else.
pub fn ruby_inspect(s: &str) -> Option<String> {
    let mut out = String::from("\"");
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'#' if matches!(b.get(i + 1), Some(b'{' | b'$' | b'@')) => out.push_str("\\#"),
            0x20..=0x7e => out.push(c as char),
            _ => return None,
        }
    }
    out.push('"');
    Some(out)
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
        Prepared::InvalidInput => Err(field_invalid_input(&req.raw_query, field, raw)
            .map(|b| req.call.json(b))
            .ok_or(crate::api::Fallback("graphql: id argument position"))),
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
    if relay_id_invalid_input(raw) {
        return Prepared::InvalidInput;
    }
    let mut s: String = raw.chars().map(|c| match c { '-' => '+', '_' => '/', c => c }).collect();
    while !s.ends_with('=') && s.len() % 4 != 0 {
        s.push('=');
    }
    let Ok(bytes) = STANDARD.decode(&s) else { return Prepared::InvalidInput };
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
    let loaded = |id: &str| loader_id(id).ok().map(|id| id.map_or(IdArg::Null, IdArg::Id));
    let legacy = raw.strip_suffix('\n').unwrap_or(raw);
    if !legacy.is_empty() && legacy.bytes().all(|b| b.is_ascii_digit()) {
        return loaded(raw);
    }
    if relay_id_invalid_input(raw) {
        return Some(IdArg::InvalidInput);
    }
    let mut s: String = raw.chars().map(|c| match c { '-' => '+', '_' => '/', c => c }).collect();
    while !s.ends_with('=') && s.len() % 4 != 0 {
        s.push('=');
    }
    let bytes = STANDARD.decode(&s).ok()?;
    let mut parts = bytes.splitn(2, |b| *b == b'-');
    let ty = parts.next().unwrap_or_default();
    let id = parts.next();
    if ty != expected_type.as_bytes() {
        return Some(IdArg::Null);
    }
    match id {
        None | Some([]) => Some(IdArg::Null),
        Some(id) => loaded(std::str::from_utf8(id).ok()?),
    }
}

/// The row `Loaders::IDLoader` loads for a raw id (`legacyNode(_id:)`, the
/// id inside a relay id); `Ok(None)` loads nil, so the field is null. It
/// keys the load by `Shard.global_id_for(raw)` and queries `where(id: raw)`.
/// Probed on Rails 12-04 (slot 3):
/// - `find`'s forms (`12`, `012`, `12\n`, `0~12`) load row 12; `1~12` is a
///   full id no row has; `-12` loads nil.
/// - Other strings load nil, unless `where(id:)` casts them to an id
///   (`12abc`, ` 12`): a row found that way is fulfilled under its own id,
///   not the key, and graphql-batch raises `KeyError` (a 500, left to Rails).
pub fn loader_id(raw: &str) -> Result<Option<i64>, crate::api::Fallback> {
    use crate::api::find::{find_id, where_id};
    match find_id(raw)? {
        Some(id) => Ok(Some(id)),
        None if where_id(raw).is_some() => {
            Err(crate::api::Fallback("graphql: IDLoader KeyError on a cast id"))
        }
        None => Ok(None),
    }
}

/// [`loader_id`] for `legacyNode(_id: $raw, type: ...)` as the document's
/// only root field: the id, or `{"data":{"legacyNode":null}}`.
pub fn legacy_node_id(req: &super::GqlRequest, raw: &str) -> Result<i64, super::Outcome> {
    match loader_id(raw) {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(Ok(req.call.json(json!({ "data": { "legacyNode": null } })))),
        Err(f) => Err(Err(f)),
    }
}

/// The id for root field `field` (`course(id: $x)`), or Rails' answer
/// when the id names nothing: `{"data":{field:null}}` or `Invalid input`.
pub fn root_id_arg(
    req: &super::GqlRequest,
    raw: &str,
    expected_type: &str,
    field: &str,
) -> Result<i64, super::Outcome> {
    match id_arg(raw, expected_type) {
        Some(IdArg::Id(id)) => Ok(id),
        Some(IdArg::Null) => Err(Ok(req.call.json(json!({ "data": { field: null } })))),
        Some(IdArg::InvalidInput) => Err(field_invalid_input(&req.raw_query, field, raw)
            .map(|b| req.call.json(b))
            .ok_or(crate::api::Fallback("graphql: id argument position"))),
        None => Err(Err(crate::api::Fallback("graphql: id argument Rails 500s on (KeyError, past i64)"))),
    }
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

tokio::task_local! {
    /// The request's `Time.zone` (`set_time_zone`), which every time a
    /// resolver loads is in.
    static TIME_ZONE: crate::routes::calendar::tz::CalTz;
}

/// Runs a request's resolvers in its `Time.zone`.
pub async fn with_time_zone<F: std::future::Future>(zone: crate::routes::calendar::tz::CalTz, f: F) -> F::Output {
    TIME_ZONE.scope(zone, f).await
}

/// A UTC `NaiveDateTime` as `Types::DateTimeType.coerce_result`
/// (`time.iso8601`) prints it: in `Time.zone`, `Z` only for UTC (and
/// outside a request).
pub fn iso8601(dt: NaiveDateTime) -> String {
    TIME_ZONE
        .try_with(|zone| crate::time_parse::oj_time(zone, dt))
        .unwrap_or_else(|_| dt.and_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Runs `f` with `Canvas::LockExplanation` dates in the request's
/// `Time.zone` (UTC outside a request).
pub fn in_request_zone<R>(f: impl FnOnce() -> R) -> R {
    match TIME_ZONE.try_with(crate::time_parse::to_local) {
        Ok(to_local) => canvas_serializers::locked_for::in_zone(to_local, f),
        Err(_) => f(),
    }
}

pub fn opt_iso8601(dt: Option<NaiveDateTime>) -> Value {
    match dt {
        Some(t) => Value::String(iso8601(t)),
        None => Value::Null,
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

/// A list variable's items. graphql-ruby's `ensure_array` takes one value
/// as a list of one; null is no list.
pub fn list_items(v: Option<&Value>) -> &[Value] {
    match v {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(v) => std::slice::from_ref(v),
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
        assert_eq!(loader_id("12\n").ok(), Some(Some(12)));
        assert_eq!(loader_id("-12").ok(), Some(None));
        assert!(loader_id("12abc").is_err());
        assert!(!relay_id_unsupported_type("U3VibWlzc2lvbi00"));
        assert_eq!(relay_id_type("U3VibWlzc2lvbi00").as_deref(), Some(&b"Submission"[..]));
        let r = field_invalid_input("query Q($id: ID!) {\n  node(id: $id) { id }\n}", "node", "4").unwrap();
        let aliased = field_invalid_input("query Q($id: ID!) {\n  n: node(id: $id) { id }\n}", "n", "4").unwrap();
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
