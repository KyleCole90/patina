//! Wave 7 GraphQL operations owned by the graphql worker.
//!
//! 1. `UpdateUserDiscussionsSplitscreenView`
//! 2. `UpdateDiscussionTopicParticipant`
//! 3. `UpdateDiscussionEntriesReadState` (one entry)
//! 4. `UpdateDiscussionEntryParticipant` (read state and rating)

use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::dashboard_rows as ddb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, encode_relay_id};
use super::ops_discussions::{PREFERRED_LANGUAGES, resolve_topic_context, view_entries};
use canvas_db::discussions_store::{self as dstore, TopicParticipantUpsert};
use super::{GqlRequest, Outcome, flag_env};

const DOC_SPLITSCREEN_PLAIN: &str = r#"
  mutation UpdateUserDiscussionsSplitscreenView($discussionsSplitscreenView: Boolean!) {
    __typename
    updateUserDiscussionsSplitscreenView(
      input: {discussionsSplitscreenView: $discussionsSplitscreenView}
    ) {
      user {
        discussionsSplitscreenView
      }
    }
  }
"#;

const DOC_SPLITSCREEN_APOLLO: &str = r#"
  mutation UpdateUserDiscussionsSplitscreenView($discussionsSplitscreenView: Boolean!) {
    __typename
    updateUserDiscussionsSplitscreenView(
      input: {discussionsSplitscreenView: $discussionsSplitscreenView}
    ) {
      user {
        discussionsSplitscreenView
        __typename
      }
      __typename
    }
  }
"#;

const DOC_TOPIC_PARTICIPANT_PLAIN: &str = r#"
  mutation UpdateDiscussionTopicParticipant(
    $discussionTopicId: ID!
    $sortOrder: DiscussionSortOrderType
    $expanded: Boolean
    $summaryEnabled: Boolean
    $preferredLanguage: PreferredLanguageType
  ) {
    updateDiscussionTopicParticipant(
      input: {discussionTopicId: $discussionTopicId, sortOrder: $sortOrder, expanded: $expanded, summaryEnabled: $summaryEnabled, preferredLanguage: $preferredLanguage}
    ) {
      discussionTopic {
        id
        participant {
          id
          sortOrder
          expanded
          summaryEnabled
          preferredLanguage
        }
      }
    }
  }
"#;

const DOC_TOPIC_PARTICIPANT_APOLLO: &str = r#"
  mutation UpdateDiscussionTopicParticipant(
    $discussionTopicId: ID!
    $sortOrder: DiscussionSortOrderType
    $expanded: Boolean
    $summaryEnabled: Boolean
    $preferredLanguage: PreferredLanguageType
  ) {
    updateDiscussionTopicParticipant(
      input: {discussionTopicId: $discussionTopicId, sortOrder: $sortOrder, expanded: $expanded, summaryEnabled: $summaryEnabled, preferredLanguage: $preferredLanguage}
    ) {
      discussionTopic {
        id
        participant {
          id
          sortOrder
          expanded
          summaryEnabled
          preferredLanguage
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_READ_STATE_PLAIN: &str = r#"
mutation UpdateDiscussionEntriesReadState($discussionEntryIds: [ID!]!, $read: Boolean!) {
  updateDiscussionEntriesReadState(
    input: {discussionEntryIds: $discussionEntryIds, read: $read}
  ) {
    discussionEntries {
      ...DiscussionEntry
    }
  }
}

fragment DiscussionEntry on DiscussionEntry {
  id
  _id
  createdAt
  updatedAt
  editedAt
  deleted
  message
  ratingCount
  ratingSum
  subentriesCount
  pinType
  pinnedBy {
    shortName
  }
  editor {
    ...DiscussionPostUser
  }
  author {
    ...DiscussionPostUser
  }
  attachment {
    ...DiscussionPostAttachment
  }
  entryParticipant {
    rating
    read
    forcedReadState
    reportType
  }
  rootEntryParticipantCounts {
    unreadCount
    repliesCount
  }
  lastReply {
    createdAt
  }
  permissions {
    ...DiscussionEntryPermissions
  }
  rootEntryId
  parentId
  quotedEntry {
    _id
    createdAt
    message
    author {
      shortName
      id
    }
    anonymousAuthor {
      shortName
      id
    }
    editor {
      shortName
      id
    }
    deleted
  }
  discussionEntryVersions {
    ...DiscussionEntryVersion
  }
  reportTypeCounts {
    inappropriateCount
    offensiveCount
    otherCount
    total
  }
  depth
}

fragment DiscussionPostUser on User {
  id
  _id
  avatarUrl
  displayName: shortName
  htmlUrl
  courseRoles
  pronouns
}

fragment DiscussionPostAttachment on File {
  id
  _id
  displayName
  url
}

fragment DiscussionEntryPermissions on DiscussionEntryPermissions {
  attach
  create
  delete
  rate
  read
  reply
  update
  viewRating
}

fragment DiscussionEntryVersion on DiscussionEntryVersion {
  _id
  id
  version
  message
  updatedAt
  createdAt
}
"#;

const DOC_READ_STATE_APOLLO: &str = r#"
mutation UpdateDiscussionEntriesReadState($discussionEntryIds: [ID!]!, $read: Boolean!) {
  updateDiscussionEntriesReadState(
    input: {discussionEntryIds: $discussionEntryIds, read: $read}
  ) {
    discussionEntries {
      ...DiscussionEntry
      __typename
    }
    __typename
  }
}

fragment DiscussionEntry on DiscussionEntry {
  id
  _id
  createdAt
  updatedAt
  editedAt
  deleted
  message
  ratingCount
  ratingSum
  subentriesCount
  pinType
  pinnedBy {
    shortName
    __typename
  }
  editor {
    ...DiscussionPostUser
    __typename
  }
  author {
    ...DiscussionPostUser
    __typename
  }
  attachment {
    ...DiscussionPostAttachment
    __typename
  }
  entryParticipant {
    rating
    read
    forcedReadState
    reportType
    __typename
  }
  rootEntryParticipantCounts {
    unreadCount
    repliesCount
    __typename
  }
  lastReply {
    createdAt
    __typename
  }
  permissions {
    ...DiscussionEntryPermissions
    __typename
  }
  rootEntryId
  parentId
  quotedEntry {
    _id
    createdAt
    message
    author {
      shortName
      id
      __typename
    }
    anonymousAuthor {
      shortName
      id
      __typename
    }
    editor {
      shortName
      id
      __typename
    }
    deleted
    __typename
  }
  discussionEntryVersions {
    ...DiscussionEntryVersion
    __typename
  }
  reportTypeCounts {
    inappropriateCount
    offensiveCount
    otherCount
    total
    __typename
  }
  depth
  __typename
}

fragment DiscussionPostUser on User {
  id
  _id
  avatarUrl
  displayName: shortName
  htmlUrl
  courseRoles
  pronouns
  __typename
}

fragment DiscussionPostAttachment on File {
  id
  _id
  displayName
  url
  __typename
}

fragment DiscussionEntryPermissions on DiscussionEntryPermissions {
  attach
  create
  delete
  rate
  read
  reply
  update
  viewRating
  __typename
}

fragment DiscussionEntryVersion on DiscussionEntryVersion {
  _id
  id
  version
  message
  updatedAt
  createdAt
  __typename
}
"#;

const DOC_ENTRY_PARTICIPANT_PLAIN: &str = r#"
mutation UpdateDiscussionEntryParticipant($discussionEntryId: ID!, $read: Boolean, $rating: RatingInputType, $forcedReadState: Boolean, $reportType: ReportType) {
  updateDiscussionEntryParticipant(
    input: {discussionEntryId: $discussionEntryId, read: $read, rating: $rating, forcedReadState: $forcedReadState, reportType: $reportType}
  ) {
    discussionEntry {
      ...DiscussionEntry
      anonymousAuthor {
        ...AnonymousUser
      }
    }
  }
}

fragment AnonymousUser on AnonymousUser {
  id
  avatarUrl
  shortName
}

fragment DiscussionEntry on DiscussionEntry {
  id
  _id
  createdAt
  updatedAt
  editedAt
  deleted
  message
  ratingCount
  ratingSum
  subentriesCount
  pinType
  pinnedBy {
    shortName
  }
  editor {
    ...DiscussionPostUser
  }
  author {
    ...DiscussionPostUser
  }
  attachment {
    ...DiscussionPostAttachment
  }
  entryParticipant {
    rating
    read
    forcedReadState
    reportType
  }
  rootEntryParticipantCounts {
    unreadCount
    repliesCount
  }
  lastReply {
    createdAt
  }
  permissions {
    ...DiscussionEntryPermissions
  }
  rootEntryId
  parentId
  quotedEntry {
    _id
    createdAt
    message
    author {
      shortName
      id
    }
    anonymousAuthor {
      shortName
      id
    }
    editor {
      shortName
      id
    }
    deleted
  }
  discussionEntryVersions {
    ...DiscussionEntryVersion
  }
  reportTypeCounts {
    inappropriateCount
    offensiveCount
    otherCount
    total
  }
  depth
}

fragment DiscussionPostUser on User {
  id
  _id
  avatarUrl
  displayName: shortName
  htmlUrl
  courseRoles
  pronouns
}

fragment DiscussionPostAttachment on File {
  id
  _id
  displayName
  url
}

fragment DiscussionEntryPermissions on DiscussionEntryPermissions {
  attach
  create
  delete
  rate
  read
  reply
  update
  viewRating
}

fragment DiscussionEntryVersion on DiscussionEntryVersion {
  _id
  id
  version
  message
  updatedAt
  createdAt
}
"#;

const DOC_ENTRY_PARTICIPANT_APOLLO: &str = r#"
mutation UpdateDiscussionEntryParticipant($discussionEntryId: ID!, $read: Boolean, $rating: RatingInputType, $forcedReadState: Boolean, $reportType: ReportType) {
  updateDiscussionEntryParticipant(
    input: {discussionEntryId: $discussionEntryId, read: $read, rating: $rating, forcedReadState: $forcedReadState, reportType: $reportType}
  ) {
    discussionEntry {
      ...DiscussionEntry
      anonymousAuthor {
        ...AnonymousUser
        __typename
      }
      __typename
    }
    __typename
  }
}

fragment AnonymousUser on AnonymousUser {
  id
  avatarUrl
  shortName
  __typename
}

fragment DiscussionEntry on DiscussionEntry {
  id
  _id
  createdAt
  updatedAt
  editedAt
  deleted
  message
  ratingCount
  ratingSum
  subentriesCount
  pinType
  pinnedBy {
    shortName
    __typename
  }
  editor {
    ...DiscussionPostUser
    __typename
  }
  author {
    ...DiscussionPostUser
    __typename
  }
  attachment {
    ...DiscussionPostAttachment
    __typename
  }
  entryParticipant {
    rating
    read
    forcedReadState
    reportType
    __typename
  }
  rootEntryParticipantCounts {
    unreadCount
    repliesCount
    __typename
  }
  lastReply {
    createdAt
    __typename
  }
  permissions {
    ...DiscussionEntryPermissions
    __typename
  }
  rootEntryId
  parentId
  quotedEntry {
    _id
    createdAt
    message
    author {
      shortName
      id
      __typename
    }
    anonymousAuthor {
      shortName
      id
      __typename
    }
    editor {
      shortName
      id
      __typename
    }
    deleted
    __typename
  }
  discussionEntryVersions {
    ...DiscussionEntryVersion
    __typename
  }
  reportTypeCounts {
    inappropriateCount
    offensiveCount
    otherCount
    total
    __typename
  }
  depth
  __typename
}

fragment DiscussionPostUser on User {
  id
  _id
  avatarUrl
  displayName: shortName
  htmlUrl
  courseRoles
  pronouns
  __typename
}

fragment DiscussionPostAttachment on File {
  id
  _id
  displayName
  url
  __typename
}

fragment DiscussionEntryPermissions on DiscussionEntryPermissions {
  attach
  create
  delete
  rate
  read
  reply
  update
  viewRating
  __typename
}

fragment DiscussionEntryVersion on DiscussionEntryVersion {
  _id
  id
  version
  message
  updatedAt
  createdAt
  __typename
}
"#;

struct Hashes {
    read_state_plain: String,
    read_state_apollo: String,
    entry_participant_plain: String,
    entry_participant_apollo: String,
    splitscreen_plain: String,
    splitscreen_apollo: String,
    topic_participant_plain: String,
    topic_participant_apollo: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        read_state_plain: doc_hash(DOC_READ_STATE_PLAIN),
        read_state_apollo: doc_hash(DOC_READ_STATE_APOLLO),
        entry_participant_plain: doc_hash(DOC_ENTRY_PARTICIPANT_PLAIN),
        entry_participant_apollo: doc_hash(DOC_ENTRY_PARTICIPANT_APOLLO),
        splitscreen_plain: doc_hash(DOC_SPLITSCREEN_PLAIN),
        splitscreen_apollo: doc_hash(DOC_SPLITSCREEN_APOLLO),
        topic_participant_plain: doc_hash(DOC_TOPIC_PARTICIPANT_PLAIN),
        topic_participant_apollo: doc_hash(DOC_TOPIC_PARTICIPANT_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "UpdateUserDiscussionsSplitscreenView" => {
            let apollo = if dh == h.splitscreen_plain {
                false
            } else if dh == h.splitscreen_apollo {
                true
            } else {
                return None;
            };
            Some(update_splitscreen(req, apollo).await)
        }
        "UpdateDiscussionTopicParticipant" => {
            let apollo = if dh == h.topic_participant_plain {
                false
            } else if dh == h.topic_participant_apollo {
                true
            } else {
                return None;
            };
            Some(update_topic_participant(req, apollo).await)
        }
        "UpdateDiscussionEntriesReadState" => {
            let apollo = if dh == h.read_state_plain {
                false
            } else if dh == h.read_state_apollo {
                true
            } else {
                return None;
            };
            Some(update_entries_read_state(req, apollo).await)
        }
        "UpdateDiscussionEntryParticipant" => {
            let apollo = if dh == h.entry_participant_plain {
                false
            } else if dh == h.entry_participant_apollo {
                true
            } else {
                return None;
            };
            Some(update_entry_participant(req, apollo).await)
        }
        _ => None,
    }
}

fn typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

/// `Mutations::UpdateUserDiscussionsSplitscreenView`: sets
/// `preferences[:discussions_splitscreen_view]` and `save!`s the user.
async fn update_splitscreen(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(Value::Bool(on)) = req.variables.get("discussionsSplitscreenView") else {
        return Err(Fallback("graphql: splitscreen non-boolean variable"));
    };
    let on = *on;
    let pool = req.call.ctx.app.db.default_pool();
    let row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .ok_or(Fallback("graphql: user not found"))?;
    let mut pairs: Vec<(YVal, YVal)> = match row.preferences.as_deref() {
        Some(s) if !s.trim().is_empty() => match yaml::decode(s) {
            Ok(YVal::Hash(h)) => h,
            _ => return Err(Fallback("graphql: unparseable prefs yaml")),
        },
        _ => Vec::new(),
    };
    let key = "discussions_splitscreen_view";
    if pairs.iter().any(|(k, _)| matches!(k, YVal::Str(s) if s == key)) {
        return Err(Fallback("graphql: splitscreen string pref key"));
    }
    let new_val = YVal::Bool(on);
    let pos = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) if s == key));
    let changed = match pos {
        Some(i) if pairs[i].1 == new_val => false,
        Some(i) => {
            pairs[i].1 = new_val;
            true
        }
        None => {
            pairs.push((YVal::Symbol(key.into()), new_val));
            true
        }
    };
    if changed || row.preferences.is_none() {
        let dumped = yaml::encode(&YVal::Hash(pairs));
        let now = req.call.ctx.clock.now_naive();
        ddb::update_user_preferences(pool, req.user_id, &dumped, now)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
    }

    let mut user = Map::new();
    user.insert("discussionsSplitscreenView".into(), Value::Bool(on));
    typename(&mut user, apollo, "User");
    let mut payload = Map::new();
    payload.insert("user".into(), Value::Object(user));
    typename(&mut payload, apollo, "UpdateUserDiscussionsSplitscreenViewPayload");
    let mut data = Map::new();
    data.insert("__typename".into(), Value::String("Mutation".into()));
    data.insert(
        "updateUserDiscussionsSplitscreenView".into(),
        Value::Object(payload),
    );
    Ok(req.call.json(data_response(data)))
}

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: db error")
}

/// `Mutations::UpdateDiscussionTopicParticipant`: requires `:read` on the
/// topic, then `update_or_create_participant` with the given input keys.
async fn update_topic_participant(req: &GqlRequest, apollo: bool) -> Outcome {
    let vars = &req.variables;
    let topic_id = match vars.get("discussionTopicId") {
        Some(Value::String(s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<i64>().map_err(|_| Fallback("graphql: topic participant id"))?
        }
        _ => return Err(Fallback("graphql: topic participant non-legacy id")),
    };
    let sort_order = match vars.get("sortOrder") {
        None => None,
        Some(Value::String(s)) if s == "asc" || s == "desc" => Some(s.as_str()),
        Some(_) => return Err(Fallback("graphql: topic participant sortOrder")),
    };
    let expanded = match vars.get("expanded") {
        None => None,
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(Value::Null) => Some(None),
        Some(_) => return Err(Fallback("graphql: topic participant expanded")),
    };
    let summary_enabled = match vars.get("summaryEnabled") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(Fallback("graphql: topic participant summaryEnabled")),
    };
    let preferred_language = match vars.get("preferredLanguage") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(g)) => match PREFERRED_LANGUAGES.iter().find(|(_, e)| e == g) {
            Some((code, _)) => Some(Some(*code)),
            None => return Err(Fallback("graphql: topic participant preferredLanguage")),
        },
        Some(_) => return Err(Fallback("graphql: topic participant preferredLanguage")),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: topic participant topic not found"));
    };
    if topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: topic participant deleted topic"));
    }
    let ctx = resolve_topic_context(pool, &topic).await?;
    let mut topic_ids = vec![topic.id];
    topic_ids.extend(topic.root_topic_id);
    let root_assignment = match topic.root_topic_id {
        Some(rt) => gdisc::find_topic(pool, rt).await.map_err(db_err)?.and_then(|t| t.assignment_id),
        None => None,
    };
    let assignments: Vec<i64> = topic.assignment_id.or(root_assignment).into_iter().collect();
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: ctx.course.iter().map(|c| CourseId(c.id)).collect(),
        groups: ctx.group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(ctx.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    let cw = CourseworkScope {
        discussion_topics: topic_ids,
        assignments,
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        // GraphQL::ExecutionError locations depend on the sent text
        return Err(Fallback("graphql: topic participant insufficient permission"));
    }
    let Some(mut part) = gdisc::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(db_err)?
    else {
        return Err(Fallback("graphql: topic participant create"));
    };

    let mut changed = false;
    if let Some(e) = expanded {
        changed |= part.expanded != e;
        part.expanded = e;
    }
    if let Some(l) = preferred_language {
        changed |= part.preferred_language.as_deref() != l;
        part.preferred_language = l.map(str::to_string);
    }
    if let Some(s) = sort_order {
        changed |= part.sort_order != s;
        part.sort_order = s.to_string();
    }
    if let Some(s) = summary_enabled {
        changed |= part.summary_enabled != s;
        part.summary_enabled = s;
    }
    if changed {
        gw7::update_topic_participant_prefs(
            pool,
            part.id,
            part.expanded,
            part.preferred_language.as_deref(),
            &part.sort_order,
            part.summary_enabled,
            now,
        )
        .await
        .map_err(db_err)?;
    }

    // `sort_order_for_user` / `expanded_for_user`
    let eff_sort = if topic.sort_order_locked || part.sort_order == "inherit" {
        topic.sort_order.clone()
    } else {
        part.sort_order.clone()
    };
    let eff_expanded = if topic.expanded_locked {
        topic.expanded
    } else {
        part.expanded.unwrap_or(topic.expanded)
    };
    let lang = part
        .preferred_language
        .as_deref()
        .and_then(|c| PREFERRED_LANGUAGES.iter().find(|(code, _)| *code == c))
        .map_or(Value::Null, |(_, g)| Value::String((*g).to_string()));

    let mut pm = Map::new();
    pm.insert("id".into(), Value::String(encode_relay_id("DiscussionParticipant", part.id)));
    pm.insert("sortOrder".into(), Value::String(eff_sort));
    pm.insert("expanded".into(), Value::Bool(eff_expanded));
    pm.insert("summaryEnabled".into(), Value::Bool(part.summary_enabled));
    pm.insert("preferredLanguage".into(), lang);
    typename(&mut pm, apollo, "DiscussionParticipant");
    let mut tm = Map::new();
    tm.insert("id".into(), Value::String(encode_relay_id("Discussion", topic.id)));
    tm.insert("participant".into(), Value::Object(pm));
    typename(&mut tm, apollo, "Discussion");
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(tm));
    typename(&mut payload, apollo, "UpdateDiscussionTopicParticipantPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionTopicParticipant".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `relay_or_legacy_id_prepare_func("DiscussionEntry")` for the ids we serve:
/// a legacy integer id. Anything else goes to Rails.
fn legacy_entry_id(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

/// Optional Boolean variable: absent or null is `None`; any other type is a
/// coercion error Rails reports, so it falls back.
fn opt_bool(req: &GqlRequest, key: &str) -> Result<Option<bool>, Fallback> {
    match req.variables.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(Fallback("graphql: entry participant non-boolean variable")),
    }
}

/// `DiscussionTopic#update_or_create_participant(current_user:, offset:)`
/// when it would create the row: Rails subscribes the author unless
/// `subscription_hold`, which this port doesn't model.
async fn topic_participant_plan(
    pool: &canvas_db::PgPool,
    topic: &gdisc::DiscussionTopicFullRow,
    user_id: i64,
) -> Result<bool, Fallback> {
    let exists = gdisc::find_topic_participant(pool, topic.id, user_id)
        .await
        .map_err(db_err)?
        .is_some();
    if !exists && topic.user_id == Some(user_id) {
        return Err(Fallback("graphql: entry read state creates author participant"));
    }
    Ok(exists)
}

async fn apply_topic_offset(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    exists: bool,
    offset: i32,
) -> Result<(), Fallback> {
    // An existing row with no change is not saved.
    if exists && offset == 0 {
        return Ok(());
    }
    let pool = req.call.ctx.app.db.default_pool();
    let default_unread = dstore::subentry_counts_by_topic(pool, &[topic.id])
        .await
        .map_err(db_err)?
        .into_iter()
        .next()
        .map_or(0, |(_, c)| c as i32);
    dstore::upsert_topic_participant(
        pool,
        &TopicParticipantUpsert {
            topic_id: topic.id,
            user_id: req.user_id,
            root_account_id: topic.root_account_id,
            default_unread_count: default_unread,
            default_subscribed: false,
            summary_enabled: topic.summary_enabled,
            new_state: None,
            offset,
            new_count: None,
            subscribed: None,
            now: req.call.ctx.clock.now_naive(),
        },
    )
    .await
    .map_err(db_err)
}

/// Loads one entry and its live topic; `None` sends the request to Rails.
async fn load_entry_and_topic(
    req: &GqlRequest,
    entry_id: i64,
) -> Result<(gdisc::DiscussionEntryFullRow, gdisc::DiscussionTopicFullRow), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: entry participant entry not found"));
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return Err(Fallback("graphql: entry participant entry without topic"));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: entry participant topic not found"));
    };
    if topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: entry participant deleted topic"));
    }
    Ok((entry, topic))
}

/// `Mutations::UpdateDiscussionEntriesReadState` for a single entry. With
/// several ids Rails returns (and offsets from) an unordered relation.
async fn update_entries_read_state(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(Value::Array(raw_ids)) = req.variables.get("discussionEntryIds") else {
        return Err(Fallback("graphql: entries read state ids not a list"));
    };
    let [raw] = raw_ids.as_slice() else {
        return Err(Fallback("graphql: entries read state not exactly one id"));
    };
    let Some(entry_id) = legacy_entry_id(raw) else {
        return Err(Fallback("graphql: entries read state non-legacy id"));
    };
    let Some(Value::Bool(read)) = req.variables.get("read") else {
        return Err(Fallback("graphql: entries read state non-boolean read"));
    };
    let pool = req.call.ctx.app.db.default_pool();
    if gw7::active_entry_ids(pool, &[entry_id]).await.map_err(db_err)?.is_empty() {
        return Err(Fallback("graphql: entries read state no active entry"));
    }
    let (entry, topic) = load_entry_and_topic(req, entry_id).await?;
    if view_entries(req, &topic, &[&entry], "read", false, false, apollo).await?.is_none() {
        // GraphQL::ExecutionError "not found" carries locations from the sent text
        return Err(Fallback("graphql: entries read state not found"));
    }
    let exists = topic_participant_plan(pool, &topic, req.user_id).await?;

    let state = if *read { "read" } else { "unread" };
    let now = req.call.ctx.clock.now_naive();
    let changed = gw7::upsert_entry_state(
        pool,
        entry.id,
        req.user_id,
        entry.root_account_id,
        state,
        Some(true),
        now,
    )
    .await
    .map_err(db_err)?;
    let n = i32::from(changed);
    apply_topic_offset(req, &topic, exists, if *read { -n } else { n }).await?;

    let Some(nodes) = view_entries(req, &topic, &[&entry], "read", true, false, apollo).await? else {
        return Err(Fallback("graphql: entries read state lost read"));
    };
    let mut payload = Map::new();
    payload.insert("discussionEntries".into(), Value::Array(nodes));
    typename(&mut payload, apollo, "UpdateDiscussionEntriesReadStatePayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntriesReadState".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `Mutations::UpdateDiscussionEntryParticipant`: `read` / `forcedReadState`.
/// Report writes stay with Rails (they enqueue a notification).
async fn update_entry_participant(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(entry_id) = req.variables.get("discussionEntryId").and_then(legacy_entry_id) else {
        return Err(Fallback("graphql: entry participant non-legacy id"));
    };
    let read = opt_bool(req, "read")?;
    let forced = opt_bool(req, "forcedReadState")?;
    if !matches!(req.variables.get("reportType"), None | Some(Value::Null)) {
        // `change_report_type` enqueues a report notification
        return Err(Fallback("graphql: entry participant report"));
    }
    let rating = match req.variables.get("rating") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s == "liked" => Some(1),
        Some(Value::String(s)) if s == "not_liked" => Some(0),
        Some(_) => return Err(Fallback("graphql: entry participant bad rating")),
    };
    let pool = req.call.ctx.app.db.default_pool();
    let (entry, topic) = load_entry_and_topic(req, entry_id).await?;
    if view_entries(req, &topic, &[&entry], "read", false, true, apollo).await?.is_none() {
        return Err(Fallback("graphql: entry participant not found"));
    }
    // Rails raises "insufficient permissions" after the read write; refuse
    // before writing anything so Rails does both.
    if rating.is_some() {
        if view_entries(req, &topic, &[&entry], "rate", false, true, apollo).await?.is_none() {
            return Err(Fallback("graphql: entry participant cannot rate"));
        }
        // `MaterializedView.for` creates a missing view row before enqueueing
        if dstore::find_materialized_view(pool, topic.id).await.map_err(db_err)?.is_none() {
            return Err(Fallback("graphql: entry participant rating without view"));
        }
    }

    if let Some(read) = read {
        let state = if read { "read" } else { "unread" };
        let current = gdisc::entry_participants_for_user(pool, &[entry.id], req.user_id)
            .await
            .map_err(db_err)?
            .remove(&entry.id)
            .map_or_else(|| "unread".to_string(), |p| p.workflow_state);
        if current != state {
            let exists = topic_participant_plan(pool, &topic, req.user_id).await?;
            let now = req.call.ctx.clock.now_naive();
            let changed = gw7::upsert_entry_state(
                pool,
                entry.id,
                req.user_id,
                entry.root_account_id,
                state,
                forced,
                now,
            )
            .await
            .map_err(db_err)?;
            dstore::update_stream_item_read_state(pool, "DiscussionEntry", entry.id, req.user_id, state)
                .await
                .map_err(db_err)?;
            if changed {
                apply_topic_offset(req, &topic, exists, if read { -1 } else { 1 }).await?;
            }
        }
    }

    if let Some(r) = rating {
        if gw7::change_rating(pool, entry.id, req.user_id, entry.root_account_id, r)
            .await
            .map_err(db_err)?
        {
            let now = req.call.ctx.clock.now_naive();
            crate::routes::discussions::entries::enqueue_materialized_view_update(pool, topic.id, now)
                .await?;
        }
    }

    let Some(entry) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: entry participant entry vanished"));
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&entry], "read", true, true, apollo).await? else {
        return Err(Fallback("graphql: entry participant lost read"));
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    typename(&mut payload, apollo, "UpdateDiscussionEntryParticipantPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntryParticipant".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}
