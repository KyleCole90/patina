//! Wave 7+ GraphQL operations owned by the graphql worker.
//!
//! 1. `UpdateUserDiscussionsSplitscreenView`
//! 2. `UpdateDiscussionTopicParticipant`
//! 3. `UpdateDiscussionEntriesReadState` (one entry)
//! 4. `UpdateDiscussionEntryParticipant` (read state and rating)
//! 5. `CreateDiscussionEntry`

use super::raised::db_err;
use std::fmt::Write as _;
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::dashboard_rows as ddb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_wave10 as gw10;
use canvas_db::graphql_w12_writes as gw12;
use canvas_db::submissions_grading as sg;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope, DiscussionEntry as PolicyEntry};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, encode_relay_id, root_field_error, parse_relay_or_legacy_id};
use super::ops_discussions::{
    PREFERRED_LANGUAGES, compute_subscription_hold, resolve_topic_context, view_entries,
};
use canvas_db::discussions_store::{self as dstore, TopicParticipantUpsert};
use super::variables::required_variable;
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

const DOC_CREATE_ENTRY_PLAIN: &str = r#"
mutation CreateDiscussionEntry($discussionTopicId: ID!, $message: String!, $parentEntryId: ID, $fileId: ID, $isAnonymousAuthor: Boolean, $quotedEntryId: ID) {
  createDiscussionEntry(
    input: {discussionTopicId: $discussionTopicId, message: $message, parentEntryId: $parentEntryId, fileId: $fileId, isAnonymousAuthor: $isAnonymousAuthor, quotedEntryId: $quotedEntryId}
  ) {
    discussionEntry {
      ...DiscussionEntry
      anonymousAuthor {
        ...AnonymousUser
      }
    }
    mySubAssignmentSubmissions {
      ...DiscussionSubmission
    }
    errors {
      ...Error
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

fragment DiscussionSubmission on Submission {
  id
  _id
  submissionStatus
  subAssignmentTag
  cachedDueDate
  submittedAt
}

fragment Error on ValidationError {
  attribute
  message
}
"#;

const DOC_CREATE_ENTRY_APOLLO: &str = r#"
mutation CreateDiscussionEntry($discussionTopicId: ID!, $message: String!, $parentEntryId: ID, $fileId: ID, $isAnonymousAuthor: Boolean, $quotedEntryId: ID) {
  createDiscussionEntry(
    input: {discussionTopicId: $discussionTopicId, message: $message, parentEntryId: $parentEntryId, fileId: $fileId, isAnonymousAuthor: $isAnonymousAuthor, quotedEntryId: $quotedEntryId}
  ) {
    discussionEntry {
      ...DiscussionEntry
      anonymousAuthor {
        ...AnonymousUser
        __typename
      }
      __typename
    }
    mySubAssignmentSubmissions {
      ...DiscussionSubmission
      __typename
    }
    errors {
      ...Error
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

fragment DiscussionSubmission on Submission {
  id
  _id
  submissionStatus
  subAssignmentTag
  cachedDueDate
  submittedAt
  __typename
}

fragment Error on ValidationError {
  attribute
  message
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
    create_entry_plain: String,
    create_entry_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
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
        create_entry_plain: doc_hash(DOC_CREATE_ENTRY_PLAIN),
        create_entry_apollo: doc_hash(DOC_CREATE_ENTRY_APOLLO),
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
        "CreateDiscussionEntry" => {
            let apollo = if dh == h.create_entry_plain {
                false
            } else if dh == h.create_entry_apollo {
                true
            } else {
                return None;
            };
            Some(create_discussion_entry(req, apollo).await)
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
        return required_variable(req, "discussionsSplitscreenView");
    };
    let on = *on;
    let pool = req.call.ctx.app.db.default_pool();
    let row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(row.preferences.as_deref())?;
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
            .map_err(crate::api::Fallback::after_write)?;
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


/// `Mutations::UpdateDiscussionTopicParticipant`: requires `:read` on the
/// topic, then `update_or_create_participant` with the given input keys.
async fn update_topic_participant(req: &GqlRequest, apollo: bool) -> Outcome {
    let vars = &req.variables;
    let Some(raw_tid) = super::helpers::var_id(vars, "discussionTopicId") else {
        return super::variables::required_variable(req, "discussionTopicId");
    };
    // Rails prepares the topic id as a `DiscussionEntry` id
    let topic_id = match super::helpers::prepared_find_id(req, &raw_tid, "DiscussionEntry", "updateDiscussionTopicParticipant") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let sort_order = match vars.get("sortOrder") {
        None => None,
        Some(Value::String(s)) => Some(s.as_str()),
        // `DiscussionSortOrderType` already, so an explicit null
        Some(_) => return Err(Fallback("graphql: topic participant null sortOrder")),
    };
    let expanded = match vars.get("expanded") {
        None => None,
        // a `Boolean`, already coerced
        Some(v) => Some(v.as_bool()),
    };
    let summary_enabled = match vars.get("summaryEnabled") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        // a `Boolean` already, so an explicit null
        Some(_) => return Err(Fallback("graphql: topic participant null summaryEnabled")),
    };
    // a `PreferredLanguageType` (every value is in the table) or null
    let preferred_language = vars
        .get("preferredLanguage")
        .map(|v| v.as_str().and_then(|g| PREFERRED_LANGUAGES.iter().find(|(_, e)| *e == g).map(|(code, _)| *code)));

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return root_field_error(req, "updateDiscussionTopicParticipant", "not found");
    };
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
        .map_err(db_err)?;
    let cw = CourseworkScope {
        discussion_topics: topic_ids,
        assignments,
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw)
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
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return root_field_error(req, "updateDiscussionTopicParticipant", "insufficient permission");
    }
    let mut part = match gdisc::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(db_err)?
    {
        Some(p) => p,
        // the author's new row subscribes them unless `subscription_hold`
        None if topic.user_id == Some(req.user_id) => {
            return Err(Fallback("graphql: topic participant create"));
        }
        // `update_or_create_participant` builds the row, then sets the input
        None => {
            apply_topic_offset(req, &topic, false, 0).await?;
            gdisc::find_topic_participant(pool, topic.id, req.user_id)
                .await
                .map_err(crate::api::Fallback::after_write)?
                .ok_or(crate::api::Fallback::AFTER_WRITE)?
        }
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

/// Optional Boolean variable: absent or null is `None`; any other type is a
/// coercion error Rails reports, so it falls back.
fn opt_bool(req: &GqlRequest, key: &str) -> Result<Option<bool>, Fallback> {
    // a `Boolean`, already coerced
    Ok(req.variables.get(key).and_then(Value::as_bool))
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

/// Loads one entry and its topic (Rails serves deleted topics here too); `None` when no entry has the id.
async fn load_entry_and_topic(
    req: &GqlRequest,
    entry_id: i64,
) -> Result<Option<(gdisc::DiscussionEntryFullRow, gdisc::DiscussionTopicFullRow)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return Ok(None);
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return Err(Fallback("graphql: entry participant entry without topic"));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: entry participant topic not found"));
    };
    Ok(Some((entry, topic)))
}

/// `Mutations::UpdateDiscussionEntriesReadState` for one or more active entries
/// in the same topic.
async fn update_entries_read_state(req: &GqlRequest, apollo: bool) -> Outcome {
    // `[ID!]!` and `Boolean!`, already coerced
    let raw_ids = super::helpers::list_items(req.variables.get("discussionEntryIds"));
    let Some(read) = super::helpers::var_bool(&req.variables, "read") else {
        return super::variables::required_variable(req, "read");
    };
    if raw_ids.is_empty() {
        // `validation_error`; the known documents select no `errors`
        let mut payload = Map::new();
        payload.insert("discussionEntries".into(), Value::Null);
        typename(&mut payload, apollo, "UpdateDiscussionEntriesReadStatePayload");
        let mut data = Map::new();
        data.insert("updateDiscussionEntriesReadState".into(), Value::Object(payload));
        return Ok(req.call.json(data_response(data)));
    }
    let mut entry_ids = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        let raw = super::helpers::id_text(raw);
        // `where(id:)` on the prepared ids
        let eid = match super::helpers::prepare_relay_or_legacy_id(&raw, "DiscussionEntry") {
            super::helpers::Prepared::Id(t) => crate::api::find::where_id(&t).unwrap_or(crate::api::find::NO_ROW),
            // the list's value is the error, which `where(id:)` finds nothing for
            super::helpers::Prepared::WrongType => {
                entry_ids = vec![crate::api::find::NO_ROW];
                break;
            }
            super::helpers::Prepared::InvalidInput => {
                return super::helpers::path_invalid_input(req, &["updateDiscussionEntriesReadState"], &raw);
            }
        };
        if !entry_ids.contains(&eid) {
            entry_ids.push(eid);
        }
    }
    let pool = req.call.ctx.app.db.default_pool();
    let active_ids = gw7::active_entry_ids(pool, &entry_ids)
        .await
        .map_err(db_err)?;
    let mut entries_map = gdisc::entries_by_ids(pool, &active_ids)
        .await
        .map_err(db_err)?;
    let entries: Vec<gdisc::DiscussionEntryFullRow> = active_ids
        .iter()
        .filter_map(|id| entries_map.remove(id))
        .collect();
    if entries.is_empty() {
        // `entries.first` is nil, so `upsert_for_entries` returns nil: no
        // write, and the payload is the empty relation
        return Ok(req.call.json(entries_read_state_payload(Vec::new(), apollo)));
    }
    let Some(topic_id) = entries[0].discussion_topic_id else {
        return Err(Fallback("graphql: entry participant entry without topic"));
    };
    if entries.iter().any(|e| e.discussion_topic_id != Some(topic_id)) {
        return Err(Fallback("graphql: entries read state mixed topics"));
    }
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: entry participant topic not found"));
    };
    if topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: entry participant deleted topic"));
    }
    let entry_refs: Vec<&gdisc::DiscussionEntryFullRow> = entries.iter().collect();
    if view_entries(req, &topic, &entry_refs, "read", false, false, apollo)
        .await?
        .is_none()
    {
        return root_field_error(req, "updateDiscussionEntriesReadState", "not found");
    }
    let exists = topic_participant_plan(pool, &topic, req.user_id).await?;

    let state = if read { "read" } else { "unread" };
    let now = req.call.ctx.clock.now_naive();
    let mut changed_count: i32 = 0;
    for entry in &entries {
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
        changed_count += i32::from(changed);
    }
    apply_topic_offset(
        req,
        &topic,
        exists,
        if read { -changed_count } else { changed_count },
    )
    .await?;

    let Some(nodes) = view_entries(req, &topic, &entry_refs, "read", true, false, apollo)
        .await
        .map_err(crate::api::Fallback::after_write)?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    Ok(req.call.json(entries_read_state_payload(nodes, apollo)))
}

fn entries_read_state_payload(nodes: Vec<Value>, apollo: bool) -> Value {
    let mut payload = Map::new();
    payload.insert("discussionEntries".into(), Value::Array(nodes));
    typename(&mut payload, apollo, "UpdateDiscussionEntriesReadStatePayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntriesReadState".into(), Value::Object(payload));
    data_response(data)
}

/// `Mutations::UpdateDiscussionEntryParticipant`: `read` / `forcedReadState`.
/// `reportType` writes the participant and enqueues the report notification.
async fn update_entry_participant(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_eid) = super::helpers::var_id(&req.variables, "discussionEntryId") else {
        return super::variables::required_variable(req, "discussionEntryId");
    };
    let entry_id = match super::helpers::prepared_find_id(req, &raw_eid, "DiscussionEntry", "updateDiscussionEntryParticipant") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let read = opt_bool(req, "read")?;
    let forced = opt_bool(req, "forcedReadState")?;
    // `ReportType` and `RatingInputType`, already coerced
    let report_type = super::helpers::var_str(&req.variables, "reportType").map(str::to_string);
    let rating = match super::helpers::var_str(&req.variables, "rating") {
        Some("liked") => Some(1),
        Some("not_liked") => Some(0),
        _ => None,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some((entry, topic)) = load_entry_and_topic(req, entry_id).await? else {
        return root_field_error(req, "updateDiscussionEntryParticipant", "not found");
    };
    if view_entries(req, &topic, &[&entry], "read", false, true, apollo).await?.is_none() {
        return root_field_error(req, "updateDiscussionEntryParticipant", "not found");
    }
    // Rails raises "insufficient permissions" after the read write; with a
    // read to write, refuse before writing anything so Rails does both.
    if rating.is_some() {
        if view_entries(req, &topic, &[&entry], "rate", false, true, apollo).await?.is_none() {
            if read.is_some() {
                return Err(Fallback("graphql: entry participant cannot rate"));
            }
            return root_field_error(req, "updateDiscussionEntryParticipant", "insufficient permissions");
        }
        // `MaterializedView.for` creates a missing view row before enqueueing
        if dstore::find_materialized_view(pool, topic.id).await.map_err(db_err)?.is_none() {
            return Err(Fallback("graphql: entry participant rating without view"));
        }
    }

    if let Some(rt) = &report_type {
        // Repeating the current report type makes Rails' `change_report_type`
        // call `.first` on nil (a 500), after any read or rating write.
        let current = gdisc::entry_participants_for_user(pool, &[entry.id], req.user_id)
            .await
            .map_err(db_err)?
            .remove(&entry.id)
            .and_then(|p| p.report_type);
        if current.as_deref() == Some(rt.as_str()) {
            return Err(Fallback("graphql: entry participant same report type"));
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

    if let Some(rt) = &report_type {
        // `change_report_type`: `delay.broadcast_report_notification(report_type)`
        // once the participant row changed.
        if gw7::change_report_type(pool, entry.id, req.user_id, entry.root_account_id, rt)
            .await
            .map_err(db_err)?
        {
            use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue};
            let now = req.call.ctx.clock.now_naive();
            let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("DiscussionEntry", entry.id, "broadcast_report_notification")
                    .arg(RubyValue::Str(rt.clone())),
            );
            let opts = RubyOptions {
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
                ..RubyOptions::default()
            };
            let mut conn = pool.acquire().await.map_err(db_err)?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    let Some(entry) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&entry], "read", true, true, apollo).await? else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    typename(&mut payload, apollo, "UpdateDiscussionEntryParticipantPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntryParticipant".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

pub(super) fn parse_id_var(
    val: Option<&Value>,
    expected_type: &str,
    err_reason: &'static str,
) -> Result<Option<i64>, Fallback> {
    // an `ID`, already coerced: a string or an integer's digits
    let Some(raw) = val.filter(|v| !v.is_null()).map(super::helpers::id_text) else { return Ok(None) };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    parse_relay_or_legacy_id(&raw, expected_type).map(Some).map_err(|_| Fallback(err_reason))
}

/// Returns true if any HTML tag in `s` appears to contain an `id=` attribute
/// (`DiscussionEntry.sanitize_config` removes `id` from all elements except
/// `a.instructure_inline_media_comment`).
fn has_html_id_attr(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            i += 1;
            let mut in_quote: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = in_quote {
                    if b == q {
                        in_quote = None;
                    }
                    i += 1;
                    continue;
                }
                if b == b'>' {
                    i += 1;
                    break;
                }
                if b == b'"' || b == b'\'' {
                    in_quote = Some(b);
                    i += 1;
                    continue;
                }
                if (b == b'i' || b == b'I')
                    && i > 0
                    && bytes[i - 1].is_ascii_whitespace()
                    && i + 1 < bytes.len()
                    && (bytes[i + 1] == b'd' || bytes[i + 1] == b'D')
                {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'=' {
                        return true;
                    }
                }
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// Sanitizes a `DiscussionEntry` message matching `Api::Html::Content.process_incoming`
/// + `DiscussionEntry.sanitize_config` (`CanvasSanitize::SANITIZE` without `id`).
/// Falls back when `Api::Html::Content` or `LinkedAttachmentHandler` would rewrite links
/// or when `id=` attributes or unsupported HTML/CSS are present.
fn sanitize_entry_html(s: &str, req_host: &str) -> Result<String, Fallback> {
    if s.len() > 65_535 {
        return Err(Fallback("graphql: CreateDiscussionEntry html sanitize"));
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("verifier=")
        || lower.contains("'/files")
        || lower.contains("\"/files")
        || lower.contains("/files/")
        || lower.contains("/media_attachments_iframe/")
        || lower.contains("instructure_inline_media_comment")
        || (!req_host.is_empty() && s.contains(req_host))
        || has_html_id_attr(s)
    {
        return Err(Fallback("graphql: CreateDiscussionEntry html sanitize"));
    }
    crate::user_content::sanitize(s)
}

/// `Nokogiri::HTML.fragment(message).search("[data-mention]").pluck("data-mention")`
/// on the sanitized message, as `User.where(id:)` casts them: a value that
/// doesn't start like a number, or is past the integer range, matches no user.
fn extract_data_mention_ids(sanitized_html: &str) -> Result<Vec<i64>, Fallback> {
    if !sanitized_html.contains("data-mention") {
        return Ok(Vec::new());
    }
    let values = canvas_a11y::user_content::attribute_values(sanitized_html, "data-mention")
        .map_err(|_| Fallback("graphql: CreateDiscussionEntry mention parse"))?;
    let mut ids = Vec::new();
    for v in values {
        if v.contains('~') {
            // a shard-relative id Switchman would translate
            return Err(Fallback("graphql: CreateDiscussionEntry mention shard id"));
        }
        if let Some(uid) = ruby_integer_cast(&v) {
            if !ids.contains(&uid) {
                ids.push(uid);
            }
        }
    }
    Ok(ids)
}

/// `ActiveModel::Type::Integer` on a string: `nil` unless it matches
/// `/\A\s*[+-]?\d/`, else `String#to_i` (digits with single underscores);
/// out of range is `nil` too.
fn ruby_integer_cast(s: &str) -> Option<i64> {
    let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let b = t.as_bytes();
    if !b.first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut digits = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            digits.push(b[i] as char);
        } else if b[i] == b'_' && b.get(i + 1).is_some_and(u8::is_ascii_digit) && b[i - 1].is_ascii_digit() {
        } else {
            break;
        }
        i += 1;
    }
    let n: i128 = digits.parse().ok()?;
    i64::try_from(if neg { -n } else { n }).ok()
}

fn build_entry_stream_item_yaml(
    entry: &gw7::StreamEntryRow,
    topic_title: Option<&str>,
    user_ids_can_see: Option<&[i64]>,
    context_short_name: &str,
) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("---\n");
    let _ = writeln!(out, "id: {}", entry.id);
    let msg = entry.message.as_deref().map(truncate_4k_bytes);
    push_yaml_opt_str(&mut out, "", "message", msg);
    push_yaml_opt_i64(&mut out, "", "discussion_topic_id", entry.discussion_topic_id);
    push_yaml_opt_i64(&mut out, "", "user_id", entry.user_id);
    push_yaml_opt_i64(&mut out, "", "parent_id", entry.parent_id);
    push_yaml_opt_dt(&mut out, "", "created_at", Some(entry.created_at));
    push_yaml_opt_dt(&mut out, "", "updated_at", Some(entry.updated_at));
    push_yaml_opt_i64(&mut out, "", "attachment_id", entry.attachment_id);
    push_yaml_opt_str(&mut out, "", "workflow_state", entry.workflow_state.as_deref());
    push_yaml_opt_dt(&mut out, "", "deleted_at", entry.deleted_at);
    push_yaml_opt_str(&mut out, "", "migration_id", entry.migration_id.as_deref());
    push_yaml_opt_i64(&mut out, "", "editor_id", entry.editor_id);
    push_yaml_opt_i64(&mut out, "", "root_entry_id", entry.root_entry_id);
    push_yaml_opt_i32(&mut out, "", "depth", entry.depth);
    push_yaml_opt_i32(&mut out, "", "rating_count", entry.rating_count);
    push_yaml_opt_i32(&mut out, "", "rating_sum", entry.rating_sum);
    let _ = writeln!(out, "root_account_id: {}", entry.root_account_id);
    let _ = writeln!(out, "legacy: {}", entry.legacy);
    let _ = writeln!(out, "include_reply_preview: {}", entry.include_reply_preview);
    let _ = writeln!(out, "is_anonymous_author: {}", entry.is_anonymous_author);
    push_yaml_opt_i64(&mut out, "", "quoted_entry_id", entry.quoted_entry_id);
    push_yaml_opt_dt(&mut out, "", "edited_at", entry.edited_at);
    push_yaml_opt_str(&mut out, "", "pin_type", entry.pin_type.as_deref());
    push_yaml_opt_i64(&mut out, "", "pinned_by_id", entry.pinned_by_id);
    push_yaml_opt_str(&mut out, "", "lti_id", entry.lti_id.as_deref());
    if let Some(uids) = user_ids_can_see {
        if uids.is_empty() {
            out.push_str("user_ids_that_can_see_responses: []\n");
        } else {
            out.push_str("user_ids_that_can_see_responses:\n");
            for uid in uids {
                let _ = writeln!(out, "- {uid}");
            }
        }
    }
    push_yaml_opt_str(&mut out, "", "title", topic_title);
    push_yaml_opt_str(&mut out, "", "user_short_name", entry.user_short_name.as_deref());
    push_yaml_opt_str(&mut out, "", "context_short_name", Some(context_short_name));
    let _ = writeln!(out, "type: {}", yaml_quote_str("DiscussionEntry"));
    out
}

/// Conservative check that `CanvasSanitize` + `Api::Html::Content.process_incoming`
/// + `parse_and_create_mentions` + `LinkedAttachmentHandler` are identity / no-ops.
pub(super) fn safe_entry_html(s: &str, req_host: &str) -> bool {
    if s.len() > 65_535 {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("data-mention")
        || lower.contains("verifier=")
        || lower.contains("/files")
        || lower.contains("instructure_inline_media_comment")
        || lower.contains("http://")
        || lower.contains("https://")
        || (!req_host.is_empty() && s.contains(req_host))
    {
        return false;
    }
    if !s.contains(['<', '>', '&']) {
        return true;
    }
    if s.contains('&') || s.contains('\r') {
        return false;
    }
    let mut stack: Vec<&str> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(rel_end) = s[i + 1..].find('>') else {
                return false;
            };
            let tag_str = &s[i + 1..i + 1 + rel_end];
            if tag_str.is_empty()
                || (tag_str.contains(['<', ' ', '\t', '\n', '/']) && !tag_str.starts_with('/'))
            {
                return false;
            }
            if let Some(close) = tag_str.strip_prefix('/') {
                if close.contains('/') || stack.pop() != Some(close) {
                    return false;
                }
            } else {
                if !matches!(
                    tag_str,
                    "b" | "i" | "em" | "strong" | "u" | "p" | "div" | "span" | "ul" | "ol" | "li"
                ) {
                    return false;
                }
                if tag_str == "p" && stack.contains(&"p") {
                    return false;
                }
                stack.push(tag_str);
            }
            i += 2 + rel_end;
        } else if bytes[i] == b'>' {
            return false;
        } else {
            i += 1;
        }
    }
    stack.is_empty()
}

/// A string scalar as Psych writes it after `key: `: plain or quoted by
/// Psych's rules (`canvas_core::yaml::encode`), or double-quoted when Psych
/// would need a multi-line block.
fn yaml_quote_str(s: &str) -> String {
    let doc = canvas_core::yaml::encode(&canvas_core::yaml::Value::Str(s.to_string()));
    if let Some(body) = doc.strip_prefix("--- ").and_then(|b| b.strip_suffix('\n')) {
        if !body.contains('\n') {
            return body.to_string();
        }
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn push_yaml_opt_str(out: &mut String, indent: &str, key: &str, val: Option<&str>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(s) => {
            let _ = writeln!(out, "{indent}{key}: {}", yaml_quote_str(s));
        }
    }
}

fn push_yaml_opt_i64(out: &mut String, indent: &str, key: &str, val: Option<i64>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(n) => {
            let _ = writeln!(out, "{indent}{key}: {n}");
        }
    }
}

fn push_yaml_opt_i32(out: &mut String, indent: &str, key: &str, val: Option<i32>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(n) => {
            let _ = writeln!(out, "{indent}{key}: {n}");
        }
    }
}

/// How a stream item's times are written: plain (`2026-01-01 00:00:00.000000 Z`),
/// or as Psych dumps a record Rails reloaded: each an
/// `ActiveSupport::TimeWithZone` whose `utc` and `time` are separate objects,
/// all sharing one anchored `Etc/UTC` zone; or, for a record just created
/// in a non-UTC `Time.zone`, as the save left them: `created_at` and
/// `updated_at` share one anchored `utc`, each `time` is the local wall clock.
#[derive(Clone, Copy)]
pub(crate) enum StreamTimes<'a> {
    Plain,
    Loaded,
    Fresh(&'a crate::routes::calendar::tz::CalTz),
}

struct TimeWriter<'a> {
    style: StreamTimes<'a>,
    zone_written: bool,
    /// `created_at`, when the save set `updated_at` to the same object
    shared_stamp: Option<NaiveDateTime>,
    anchors: u32,
    zone_anchor: u32,
    stamp_anchor: u32,
}

impl TimeWriter<'_> {
    fn push(&mut self, out: &mut String, indent: &str, key: &str, val: Option<NaiveDateTime>) {
        let Some(dt) = val else {
            let _ = writeln!(out, "{indent}{key}: ");
            return;
        };
        if let StreamTimes::Fresh(zone) = self.style {
            let utc = dt.format("%Y-%m-%d %H:%M:%S%.9f Z");
            let _ = writeln!(out, "{indent}{key}: !ruby/object:ActiveSupport::TimeWithZone");
            match (indent, key, self.shared_stamp) {
                ("", "created_at", Some(_)) => {
                    self.anchors += 1;
                    self.stamp_anchor = self.anchors;
                    let _ = writeln!(out, "{indent}  utc: &{} {utc}", self.anchors);
                }
                ("", "updated_at", Some(_)) => {
                    let _ = writeln!(out, "{indent}  utc: *{}", self.stamp_anchor);
                }
                _ => {
                    let _ = writeln!(out, "{indent}  utc: {utc}");
                }
            }
            if self.zone_written {
                let _ = writeln!(out, "{indent}  zone: *{}", self.zone_anchor);
            } else {
                self.zone_written = true;
                self.anchors += 1;
                self.zone_anchor = self.anchors;
                let _ = writeln!(out, "{indent}  zone: &{} !ruby/object:ActiveSupport::TimeZone", self.anchors);
                let _ = writeln!(out, "{indent}    name: {}", zone.iana);
            }
            let _ = writeln!(out, "{indent}  time: {}", zone.utc_to_local(dt).format("%Y-%m-%d %H:%M:%S%.9f Z"));
            return;
        }
        if matches!(self.style, StreamTimes::Plain) {
            let _ = writeln!(out, "{indent}{key}: {} Z", dt.format("%Y-%m-%d %H:%M:%S%.6f"));
            return;
        }
        let t = dt.format("%Y-%m-%d %H:%M:%S%.9f Z");
        let _ = writeln!(out, "{indent}{key}: !ruby/object:ActiveSupport::TimeWithZone");
        let _ = writeln!(out, "{indent}  utc: {t}");
        if self.zone_written {
            let _ = writeln!(out, "{indent}  zone: *1");
        } else {
            self.zone_written = true;
            let _ = writeln!(out, "{indent}  zone: &1 !ruby/object:ActiveSupport::TimeZone");
            let _ = writeln!(out, "{indent}    name: Etc/UTC");
        }
        let _ = writeln!(out, "{indent}  time: {t}");
    }
}

fn push_yaml_opt_dt(out: &mut String, indent: &str, key: &str, val: Option<NaiveDateTime>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(dt) => {
            let _ = writeln!(out, "{indent}{key}: {} Z", dt.format("%Y-%m-%d %H:%M:%S%.6f"));
        }
    }
}

fn truncate_4k_bytes(s: &str) -> &str {
    if s.len() <= 4096 {
        return s;
    }
    let mut end = 4096;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(super) fn build_topic_stream_item_yaml(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
) -> String {
    build_topic_stream_item_yaml_ext(
        topic,
        extra,
        total_root_entries,
        entries,
        context_short_name,
        None,
        None,
        StreamTimes::Plain,
    )
}

pub(crate) fn build_topic_stream_item_yaml_ext(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
) -> String {
    build_topic_stream_item_yaml_keyed(
        topic,
        extra,
        total_root_entries,
        entries,
        context_short_name,
        user_ids_can_see,
        attachment,
        times,
        false,
    )
}

/// `build_topic_stream_item_yaml_ext`; `updated` leads with `context_id`,
/// `unlock_at` and `lock_at`, the attributes a REST update reads before the
/// save, which `attributes` then lists first.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_topic_stream_item_yaml_keyed(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
    updated: bool,
) -> String {
    let shared_stamp = Some(topic.created_at).filter(|c| *c == topic.updated_at);
    let mut tw = TimeWriter { style: times, zone_written: false, shared_stamp, anchors: 0, zone_anchor: 0, stamp_anchor: 0 };
    let mut out = String::with_capacity(2048);
    out.push_str("---\n");
    if updated {
        let _ = writeln!(out, "context_id: {}", topic.context_id);
        tw.push(&mut out, "", "unlock_at", topic.unlock_at);
        tw.push(&mut out, "", "lock_at", topic.lock_at);
    }
    let _ = writeln!(out, "id: {}", topic.id);
    push_yaml_opt_str(&mut out, "", "title", topic.title.as_deref());
    push_yaml_opt_str(&mut out, "", "message", topic.message.as_deref());
    if !updated {
        let _ = writeln!(out, "context_id: {}", topic.context_id);
    }
    let _ = writeln!(out, "context_type: {}", yaml_quote_str(&topic.context_type));
    let kind_str = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    let _ = writeln!(out, "type: {}", yaml_quote_str(kind_str));
    push_yaml_opt_i64(&mut out, "", "user_id", topic.user_id);
    let _ = writeln!(out, "workflow_state: {}", yaml_quote_str(&topic.workflow_state));
    tw.push(&mut out, "", "last_reply_at", topic.last_reply_at);
    tw.push(&mut out, "", "created_at", Some(topic.created_at));
    tw.push(&mut out, "", "updated_at", Some(topic.updated_at));
    tw.push(&mut out, "", "delayed_post_at", topic.delayed_post_at);
    tw.push(&mut out, "", "posted_at", topic.posted_at);
    push_yaml_opt_i64(&mut out, "", "assignment_id", topic.assignment_id);
    push_yaml_opt_i64(&mut out, "", "attachment_id", topic.attachment_id);
    tw.push(&mut out, "", "deleted_at", topic.deleted_at);
    push_yaml_opt_i64(&mut out, "", "root_topic_id", topic.root_topic_id);
    let _ = writeln!(out, "could_be_locked: {}", topic.could_be_locked);
    push_yaml_opt_i64(&mut out, "", "cloned_item_id", topic.cloned_item_id);
    push_yaml_opt_str(&mut out, "", "context_code", extra.context_code.as_deref());
    push_yaml_opt_i32(&mut out, "", "position", extra.position);
    push_yaml_opt_str(&mut out, "", "migration_id", extra.migration_id.as_deref());
    push_yaml_opt_i64(&mut out, "", "old_assignment_id", extra.old_assignment_id);
    tw.push(&mut out, "", "subtopics_refreshed_at", extra.subtopics_refreshed_at);
    push_yaml_opt_i64(&mut out, "", "last_assignment_id", extra.last_assignment_id);
    push_yaml_opt_i64(&mut out, "", "external_feed_id", extra.external_feed_id);
    push_yaml_opt_i64(&mut out, "", "editor_id", topic.editor_id);
    let _ = writeln!(out, "podcast_enabled: {}", topic.podcast_enabled);
    let _ = writeln!(out, "podcast_has_student_posts: {}", topic.podcast_has_student_posts);
    let _ = writeln!(out, "require_initial_post: {}", topic.require_initial_post);
    push_yaml_opt_str(&mut out, "", "discussion_type", topic.discussion_type.as_deref());
    if !updated {
        tw.push(&mut out, "", "lock_at", topic.lock_at);
    }
    let _ = writeln!(out, "pinned: {}", topic.pinned);
    let _ = writeln!(out, "locked: {}", topic.locked);
    push_yaml_opt_i64(&mut out, "", "group_category_id", topic.group_category_id);
    let _ = writeln!(out, "allow_rating: {}", topic.allow_rating);
    let _ = writeln!(out, "only_graders_can_rate: {}", topic.only_graders_can_rate);
    let _ = writeln!(out, "sort_by_rating: {}", topic.sort_by_rating);
    tw.push(&mut out, "", "todo_date", topic.todo_date);
    let _ = writeln!(out, "is_section_specific: {}", topic.is_section_specific);
    let _ = writeln!(out, "root_account_id: {}", topic.root_account_id);
    push_yaml_opt_str(&mut out, "", "anonymous_state", topic.anonymous_state.as_deref());
    let _ = writeln!(out, "is_anonymous_author: {}", topic.is_anonymous_author);
    let _ = writeln!(
        out,
        "reply_to_entry_required_count: {}",
        topic.reply_to_entry_required_count
    );
    if !updated {
        tw.push(&mut out, "", "unlock_at", topic.unlock_at);
    }
    let _ = writeln!(out, "only_visible_to_overrides: {}", topic.only_visible_to_overrides);
    let _ = writeln!(out, "summary_enabled: {}", topic.summary_enabled);
    tw.push(&mut out, "", "edited_at", topic.edited_at);
    let _ = writeln!(out, "sort_order: {}", yaml_quote_str(&topic.sort_order));
    let _ = writeln!(out, "sort_order_locked: {}", topic.sort_order_locked);
    let _ = writeln!(out, "expanded: {}", topic.expanded);
    let _ = writeln!(out, "expanded_locked: {}", topic.expanded_locked);
    match extra.ordered_pinned_posts.as_deref() {
        Some(posts) if !posts.is_empty() => {
            out.push_str("ordered_pinned_posts:\n");
            for pid in posts {
                let _ = writeln!(out, "- {pid}");
            }
        }
        _ => {
            out.push_str("ordered_pinned_posts: []\n");
        }
    }
    if let Some(uids) = user_ids_can_see {
        if uids.is_empty() {
            out.push_str("user_ids_that_can_see_responses: []\n");
        } else {
            out.push_str("user_ids_that_can_see_responses:\n");
            for uid in uids {
                let _ = writeln!(out, "- {uid}");
            }
        }
    }
    let _ = writeln!(out, "total_root_discussion_entries: {total_root_entries}");
    if entries.is_empty() {
        out.push_str(":root_discussion_entries: []\n");
    } else {
        out.push_str(":root_discussion_entries:\n");
        for e in entries {
            let _ = writeln!(out, "- id: {}", e.id);
            let msg = e.message.as_deref().map(truncate_4k_bytes);
            push_yaml_opt_str(&mut out, "  ", "message", msg);
            push_yaml_opt_i64(&mut out, "  ", "discussion_topic_id", e.discussion_topic_id);
            push_yaml_opt_i64(&mut out, "  ", "user_id", e.user_id);
            push_yaml_opt_i64(&mut out, "  ", "parent_id", e.parent_id);
            tw.push(&mut out, "  ", "created_at", Some(e.created_at));
            tw.push(&mut out, "  ", "updated_at", Some(e.updated_at));
            push_yaml_opt_i64(&mut out, "  ", "attachment_id", e.attachment_id);
            push_yaml_opt_str(&mut out, "  ", "workflow_state", e.workflow_state.as_deref());
            tw.push(&mut out, "  ", "deleted_at", e.deleted_at);
            push_yaml_opt_str(&mut out, "  ", "migration_id", e.migration_id.as_deref());
            push_yaml_opt_i64(&mut out, "  ", "editor_id", e.editor_id);
            push_yaml_opt_i64(&mut out, "  ", "root_entry_id", e.root_entry_id);
            push_yaml_opt_i32(&mut out, "  ", "depth", e.depth);
            push_yaml_opt_i32(&mut out, "  ", "rating_count", e.rating_count);
            push_yaml_opt_i32(&mut out, "  ", "rating_sum", e.rating_sum);
            let _ = writeln!(out, "  root_account_id: {}", e.root_account_id);
            let _ = writeln!(out, "  legacy: {}", e.legacy);
            let _ = writeln!(out, "  include_reply_preview: {}", e.include_reply_preview);
            let _ = writeln!(out, "  is_anonymous_author: {}", e.is_anonymous_author);
            push_yaml_opt_i64(&mut out, "  ", "quoted_entry_id", e.quoted_entry_id);
            tw.push(&mut out, "  ", "edited_at", e.edited_at);
            push_yaml_opt_str(&mut out, "  ", "pin_type", e.pin_type.as_deref());
            push_yaml_opt_i64(&mut out, "  ", "pinned_by_id", e.pinned_by_id);
            push_yaml_opt_str(&mut out, "  ", "lti_id", e.lti_id.as_deref());
            if let Some(sn) = e.user_short_name.as_deref() {
                push_yaml_opt_str(&mut out, "  ", "user_short_name", Some(sn));
            }
        }
    }
    if let Some((att_id, att_name)) = attachment {
        out.push_str(":attachment:\n");
        let _ = writeln!(out, "  id: {att_id}");
        push_yaml_opt_str(&mut out, "  ", "display_name", att_name);
    }
    push_yaml_opt_str(&mut out, "", "context_short_name", Some(context_short_name));
    push_yaml_opt_str(&mut out, "", "user_short_name", extra.user_short_name.as_deref());
    out
}

fn create_entry_validation_error(req: &GqlRequest, apollo: bool, msg: &str) -> Outcome {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String("message".into()));
    err.insert("message".into(), Value::String(msg.into()));
    typename(&mut err, apollo, "ValidationError");
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), Value::Null);
    payload.insert("mySubAssignmentSubmissions".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    typename(&mut payload, apollo, "CreateDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("createDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `log_asset_access(topic, "topics", "topics", "participate")` in the topic's
/// course or group, with the user's membership there.
async fn log_topic_participate(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    ctx: &super::ops_discussions::ResolvedContext,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let pool = req.call.ctx.app.db.default_pool();
    let (context_type, membership) = match (topic.context_type.as_str(), &ctx.group) {
        ("Group", Some(g)) => (
            "Group",
            canvas_db::discussions_store::user_group_membership_uuid(pool, g.id, req.user_id)
                .await?
                .map(|_| "GroupMembership".to_string()),
        ),
        _ => (
            "Course",
            canvas_db::discussions_store::user_course_enrollment_feed(pool, topic.context_id, req.user_id)
                .await?
                .map(|(_, t)| t),
        ),
    };
    // `asset_string` names the base class: an Announcement is a discussion_topic
    let asset = format!("discussion_topic_{}", topic.id);
    canvas_db::discussions_store::log_asset_participate(
        pool,
        req.user_id,
        context_type,
        topic.context_id,
        ctx.root_account_id,
        &asset,
        "topics",
        "topics",
        topic.title.as_deref(),
        membership.as_deref(),
        now,
    )
    .await
}

/// `Mutations::CreateDiscussionEntry` for ungraded discussion topics.
/// `Mutations::CreateDiscussionEntry`, then the controller's
/// `prep_page_view_for_create_discussion_entry`: its
/// `DiscussionTopic.find(raw id)` casts the variable, so for a relay id it
/// finds no row and raises after the mutation ran (Rails' API 404).
async fn create_discussion_entry(req: &GqlRequest, apollo: bool) -> Outcome {
    let found_by_cast = match req.variables.get("discussionTopicId") {
        Some(Value::String(s)) if s.bytes().all(|b| b.is_ascii_digit()) => true,
        Some(Value::Number(_)) => true,
        Some(Value::String(s)) if crate::api::find::where_id(s).is_none() => false,
        // a cast id (`12abc`) the find may resolve to another row
        _ => return Err(Fallback("graphql: CreateDiscussionEntry relay topic id")),
    };
    let out = create_discussion_entry_as(req, apollo, found_by_cast).await;
    match out {
        Ok(_) if !found_by_cast => Ok(req.call.error(crate::api::ApiError::NotFound)),
        out => out,
    }
}

/// [`create_discussion_entry`]'s mutation; `page_view` logs the participate
/// access the controller's `find` reaches.
async fn create_discussion_entry_as(req: &GqlRequest, apollo: bool, page_view: bool) -> Outcome {
    let Some(topic_id) = parse_id_var(
        req.variables.get("discussionTopicId"),
        "DiscussionTopic",
        "graphql: CreateDiscussionEntry invalid topic id",
    )? else {
        return required_variable(req, "discussionTopicId");
    };
    let Some(Value::String(message)) = req.variables.get("message") else {
        return Err(Fallback("graphql: CreateDiscussionEntry missing message"));
    };
    let parent_entry_id = parse_id_var(
        req.variables.get("parentEntryId"),
        "DiscussionEntry",
        "graphql: CreateDiscussionEntry invalid parentEntryId",
    )?;
    let file_id = parse_id_var(
        req.variables.get("fileId"),
        "Attachment",
        "graphql: CreateDiscussionEntry invalid fileId",
    )?;
    let quoted_entry_id = parse_id_var(
        req.variables.get("quotedEntryId"),
        "DiscussionEntry",
        "graphql: CreateDiscussionEntry invalid quotedEntryId",
    )?;
    let is_anonymous_author = opt_bool(req, "isAnonymousAuthor")?.unwrap_or(false);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        // `prep_page_view_for_create_discussion_entry`'s `find`, before the
        // query runs: the API 404
        return Err(Fallback::NOT_FOUND);
    };
    if topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: CreateDiscussionEntry deleted topic"));
    }

    let ctx = resolve_topic_context(pool, &topic).await?;

    // Evaluate topic :read, draft entry :create, and attach permissions.
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: ctx.course.iter().map(|c| CourseId(c.id)).collect(),
        groups: ctx.group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(ctx.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let mut cw_topic_ids = vec![topic.id];
    cw_topic_ids.extend(topic.root_topic_id);
    let root_assignment = match topic.root_topic_id {
        Some(rt) => gdisc::find_topic(pool, rt)
            .await
            .map_err(db_err)?
            .and_then(|t| t.assignment_id),
        None => None,
    };
    let effective_assignment_id = topic.assignment_id.or(root_assignment);
    let cw_scope = CourseworkScope {
        discussion_topics: cw_topic_ids,
        assignments: effective_assignment_id.into_iter().collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_create, can_attach, is_student_participant) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let draft = PolicyEntry {
                id: 0,
                discussion_topic_id: topic.id,
                user_id: Some(uid),
                workflow_state: "active".into(),
            };
            let cr = p.grants(dt, Some(uid), "read");
            let cc = p.grants(&draft, Some(uid), "create");
            let ca = p.grants(dt, Some(uid), "attach") || p.grants(&draft, Some(uid), "attach");
            let stud = ctx.course.as_ref().is_some_and(|c| {
                facts
                    .courses
                    .get(&CourseId(c.id))
                    .is_some_and(|cf| p.grants(cf, Some(uid), "participate_as_student"))
            });
            (cr, cc, ca, stud)
        })
        .await
        .map_err(db_err)?;

    if !can_read {
        return root_field_error(req, "createDiscussionEntry", "not found");
    }

    let disc_type = topic.discussion_type.as_deref().unwrap_or("not_threaded");
    if disc_type == "flat" {
        return Err(Fallback("graphql: CreateDiscussionEntry flat topic"));
    }
    if disc_type != "threaded" && parent_entry_id.is_some() {
        return Err(Fallback("graphql: CreateDiscussionEntry non-threaded reply"));
    }

    if !can_create {
        return create_entry_validation_error(req, apollo, "Insufficient Permissions");
    }

    let (root_entry_id, depth) = if let Some(pid) = parent_entry_id {
        let Some((p_id, p_root, p_depth)) = gw7::find_entry_for_parent(pool, topic.id, pid)
            .await
            .map_err(db_err)?
        else {
            return Err(Fallback("graphql: CreateDiscussionEntry parent not found"));
        };
        let d = p_depth.unwrap_or(0) + 1;
        if d > 50 {
            return Err(Fallback("graphql: CreateDiscussionEntry max depth"));
        }
        (Some(p_root.unwrap_or(p_id)), d)
    } else {
        (None, 1)
    };

    if let Some(qid) = quoted_entry_id {
        if !gw7::entry_exists(pool, qid).await.map_err(db_err)? {
            return Err(Fallback("graphql: CreateDiscussionEntry quoted not found"));
        }
    }

    if let Some(fid) = file_id {
        let Some(owner_id) = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)? else {
            return Err(Fallback("graphql: CreateDiscussionEntry attachment not found"));
        };
        if owner_id != Some(req.user_id) {
            return Err(Fallback("graphql: CreateDiscussionEntry attachment wrong owner"));
        }
        if !can_attach {
            return create_entry_validation_error(req, apollo, "Insufficient attach permissions");
        }
    }

    // Side-effect & HTML sanitization guards (before any writes).
    let req_host = req
        .call
        .origin
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let cleaned_message = sanitize_entry_html(message, req_host)?;
    // Precheck `view_entries` / `safe_entry_message` attachment-link fallback BEFORE writing.
    if cleaned_message.contains("/files/")
        || cleaned_message.contains("data-api-endpoint")
        || cleaned_message.contains("instructure_file_link")
        || cleaned_message.contains("media_comment")
    {
        return Err(Fallback("graphql: CreateDiscussionEntry attachment links"));
    }
    let raw_mention_ids = extract_data_mention_ids(&cleaned_message)?;
    let mentioned_user_ids = if raw_mention_ids.is_empty() {
        Vec::new()
    } else {
        gw7::existing_user_ids(pool, &raw_mention_ids)
            .await
            .map_err(db_err)?
    };

    // Graded topic handling: non-students never create/update submissions; students
    // who already have an active `discussion_topic` submission only sync `attachment_ids`.
    let mut existing_graded_sub: Option<(i64, Option<String>)> = None;
    let mut first_submission_assignment: Option<i64> = None;
    // the submitter's entry attachments, all theirs (`update_attachment_associations`)
    let mut graded_attachment_ids: Vec<i64> = Vec::new();
    // checkpoints: (sub assignment, submitted_at) to submit, and existing submissions
    let mut checkpoint_submits: Vec<(i64, NaiveDateTime)> = Vec::new();
    let mut checkpoint_existing: Vec<(i64, Option<String>)> = Vec::new();
    // `active_participants_with_visibility`: a differentiated assignment's
    // stream item goes to the students who can see it, and the admins
    let mut stream_visibility_assignment: Option<i64> = None;
    if let Some(aid) = effective_assignment_id {
        if gdisc::assignment_has_lti_asset_processors(pool, aid)
            .await
            .map_err(db_err)?
        {
            return Err(Fallback("graphql: CreateDiscussionEntry lti asset processor"));
        }
        let Some(asgn) = gw7::find_graded_topic_assignment(pool, aid)
            .await
            .map_err(db_err)?
        else {
            return Err(Fallback("graphql: CreateDiscussionEntry graded topic"));
        };
        if asgn.has_sub_assignments && !is_student_participant {
            return Err(Fallback("graphql: CreateDiscussionEntry graded topic"));
        }
        // Overrides only shape a student's submission (`visible_to_user?` and
        // its due date), which `SubmissionLifecycleManager` already wrote on
        // the row a first entry submits; an instructor's entry submits nothing
        let differentiated = asgn.only_visible_to_overrides
            || gw7::has_active_overrides_for_assignment(pool, aid)
                .await
                .map_err(db_err)?;
        if differentiated
            && is_student_participant
            && (asgn.has_sub_assignments
                || gw7::find_active_submission_for_user(pool, aid, req.user_id)
                    .await
                    .map_err(db_err)?
                    .is_none())
        {
            return Err(Fallback("graphql: CreateDiscussionEntry graded overrides"));
        }
        if differentiated {
            stream_visibility_assignment = topic.assignment_id;
        }
        if is_student_participant {
            // a group's child topic submits for the group; a root topic
            // submits through the student's child topic
            let group_child = topic.root_topic_id.is_some() && topic.context_type == "Group";
            if (asgn.group_category_id.is_some() || topic.root_topic_id.is_some()) && !group_child {
                return Err(Fallback("graphql: CreateDiscussionEntry graded topic group"));
            }
            let mut att_ids = gw7::user_entry_attachment_ids(pool, topic.id, req.user_id).await.map_err(db_err)?;
            att_ids.extend(file_id);
            att_ids.sort_unstable();
            if !att_ids.is_empty() {
                let rows = gdisc::attachments_by_ids(pool, &att_ids).await.map_err(db_err)?;
                if att_ids
                    .iter()
                    .any(|a| rows.get(a).is_none_or(|r| r.context_type != "User" || r.context_id != req.user_id))
                {
                    return Err(Fallback("graphql: CreateDiscussionEntry graded topic attachments"));
                }
            }
            graded_attachment_ids = att_ids;
            if asgn.has_sub_assignments {
                let course = ctx.course.as_ref().ok_or(Fallback("graphql: CreateDiscussionEntry graded topic"))?;
                if asgn.group_category_id.is_some() || topic.root_topic_id.is_some() {
                    return Err(Fallback("graphql: CreateDiscussionEntry checkpoints group"));
                }
                plan_checkpoint_submissions(
                    req,
                    &topic,
                    course.account_id,
                    aid,
                    parent_entry_id.is_none(),
                    now,
                    &mut checkpoint_submits,
                    &mut checkpoint_existing,
                )
                .await?;
            }
            // a checkpointed parent's submission follows its checkpoints' (aggregate)
            if !asgn.has_sub_assignments {
            let sub = gw7::find_active_submission_for_user(pool, aid, req.user_id)
                .await
                .map_err(db_err)?;
            match sub {
                Some((sub_id, Some(st), ws, att_ids))
                    if st == "discussion_topic" && ws != "unsubmitted" =>
                {
                    existing_graded_sub = Some((sub_id, att_ids));
                }
                // `ensure_particular_submission`: the first entry submits.
                _ => {
                    let meta = sg::load_assignment_submit_meta(pool, aid)
                        .await
                        .map_err(db_err)?
                        .ok_or(Fallback("graphql: CreateDiscussionEntry graded topic"))?;
                    if meta.turnitin_enabled || meta.has_tool_lookup || meta.has_asset_processors {
                        return Err(Fallback("graphql: CreateDiscussionEntry graded topic plagiarism"));
                    }
                    if ctx.course.is_none() {
                        return Err(Fallback("graphql: CreateDiscussionEntry graded topic"));
                    }
                    first_submission_assignment = Some(aid);
                }
            }
            }
        }
    }

    let mut tag_topic_ids = vec![topic.id];
    if let Some(rtid) = topic.root_topic_id {
        tag_topic_ids.push(rtid);
    }
    // `DiscussionEntry#context_module_action` (after_save, inline in test mode):
    // `DiscussionTopic#context_module_action(user, :contributed)` on the topic's
    // and its assignment's module items, after the entry and its submission.
    let mut module_contents: Vec<(&str, i64)> = vec![("DiscussionTopic", topic.id)];
    module_contents.extend(topic.assignment_id.map(|a| ("Assignment", a)));
    let tags = canvas_db::discussions_store::context_module_tags_for_contents(pool, &module_contents)
        .await
        .map_err(db_err)?;
    let module_action_course = if !tags.is_empty()
        || gw7::has_context_module_tags_for_topics(pool, &tag_topic_ids)
            .await
            .map_err(db_err)?
    {
        let course = match (&ctx.course, topic.root_topic_id) {
            (Some(c), None) => c,
            _ => return Err(Fallback("graphql: CreateDiscussionEntry module tag")),
        };
        // the module action's own fallbacks, checked before the entry is written
        if tags.len() > 1 {
            return Err(Fallback("graphql: CreateDiscussionEntry module tag"));
        }
        let module_ids: Vec<i64> = tags.iter().filter_map(|t| t.1).collect();
        let modules = canvas_db::modules_rows::context_modules_by_ids(pool, &module_ids).await.map_err(db_err)?;
        if modules
            .iter()
            .any(|m| m.completion_events.as_deref().is_some_and(|e| e.split(',').any(|e| e == "publish_final_grade")))
        {
            return Err(Fallback("graphql: CreateDiscussionEntry module tag"));
        }
        Some(course.id)
    } else {
        None
    };
    // `subscribers - [user] - mentioned_users` and Discussion Mention aren't
    // modeled with mentions
    if !mentioned_user_ids.is_empty()
        && gw7::has_any_notification(pool, &["New Discussion Entry", "Announcement Reply", "Discussion Mention"])
            .await
            .map_err(db_err)?
    {
        return Err(Fallback("graphql: CreateDiscussionEntry mention notification"));
    }
    let broadcast = crate::notifications::plan_entry(
        pool,
        &crate::notifications::EntryFacts {
            topic_id: topic.id,
            topic_user_id: topic.user_id,
            title: topic.title.as_deref().unwrap_or(""),
            is_announcement: topic.is_announcement(),
            anonymous: topic.anonymous_state.is_some(),
            context_type: &topic.context_type,
            context_id: topic.context_id,
            graded: effective_assignment_id.is_some(),
            root_account_id: topic.root_account_id,
            author: req.user_id,
            message: &cleaned_message,
        },
    )
    .await?;
    if dstore::find_materialized_view(pool, topic.id)
        .await
        .map_err(db_err)?
        .is_none()
    {
        return Err(Fallback("graphql: CreateDiscussionEntry missing materialized view"));
    }

    // Check StreamItem preconditions for top-level entries (`root_entry_id.is_none()`).
    let stream_recipients: Option<Vec<i64>> = if root_entry_id.is_none() {
        if topic.workflow_state != "active"
            || (now - topic.created_at).num_days() >= 14
            || topic.delayed_post_at.is_some_and(|d| d > now)
            || topic.unlock_at.is_some_and(|d| d > now)
            || topic.lock_at.is_some_and(|d| d < now)
            || gw7::has_active_overrides_for_topic(pool, topic.id)
                .await
                .map_err(db_err)?
        {
            return Err(Fallback("graphql: CreateDiscussionEntry complex stream item"));
        }
        let mut recips = match topic.context_type.as_str() {
            "Course" => {
                let c = ctx.course.as_ref().unwrap();
                if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                    return Err(Fallback("graphql: CreateDiscussionEntry inactive course stream"));
                }
                let mut base = gw7::active_course_participant_ids(pool, c.id, now)
                    .await
                    .map_err(db_err)?;
                if let Some(aid) = stream_visibility_assignment {
                    let admins = canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id)
                        .await
                        .map_err(db_err)?;
                    let mut kept = Vec::with_capacity(base.len());
                    for uid in base {
                        if admins.contains(&uid)
                            || canvas_db::modules_rows::visible_assignment_ids_for_students(pool, c.id, &[uid])
                                .await
                                .map_err(db_err)?
                                .contains(&aid)
                        {
                            kept.push(uid);
                        }
                    }
                    base = kept;
                }
                if topic.is_section_specific {
                    let sids = gw7::topic_section_visibility_ids(pool, topic.id)
                        .await
                        .map_err(db_err)?;
                    gw10::filter_users_with_section_visibility(pool, c.id, &sids, &base)
                        .await
                        .map_err(db_err)?
                } else {
                    base
                }
            }
            "Group" => {
                if topic.is_section_specific || stream_visibility_assignment.is_some() {
                    return Err(Fallback("graphql: CreateDiscussionEntry complex stream item"));
                }
                let g = ctx.group.as_ref().unwrap();
                if g.workflow_state != "available" {
                    return Err(Fallback("graphql: CreateDiscussionEntry inactive group stream"));
                }
                if let Some(c) = &ctx.course {
                    if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                        return Err(Fallback("graphql: CreateDiscussionEntry inactive course stream"));
                    }
                }
                gw7::active_group_participant_ids(
                    pool,
                    g.id,
                    ctx.course.as_ref().map(|c| c.id),
                    now,
                )
                .await
                .map_err(db_err)?
            }
            _ => unreachable!("resolve_topic_context accepts only Course and Group topics"),
        };
        if let Some(author_id) = topic.user_id {
            if !recips.contains(&author_id) {
                recips.push(author_id);
            }
        }
        recips.sort_unstable();
        recips.dedup();
        Some(recips)
    } else {
        None
    };

    // UTC timezone check (same as view_entries) BEFORE writing so we never write and then fall back.
    if view_entries(req, &topic, &[], "read", false, true, apollo).await?.is_none() {
        return Err(Fallback("graphql: CreateDiscussionEntry precheck"));
    }

    // `submit_homework`'s own fallbacks (notifications, the grade change audit
    // partition, conditional release), checked before the entry is written
    let submit_ids = first_submission_assignment.into_iter().chain(checkpoint_submits.iter().map(|(aid, _)| *aid));
    for aid in submit_ids {
        // (its submit runs the module actions: `submit_first_discussion_entry`)
        canvas_db::module_events::collect(sg::submit_homework_precheck(pool, aid, req.user_id, now))
            .await
            .0
            .map_err(|_| Fallback("graphql: CreateDiscussionEntry graded topic submit_homework"))?;
    }
    if first_submission_assignment.is_some() || !checkpoint_submits.is_empty() {
        crate::routes::submissions::sub_encryption_key(&req.call)?;
        flag_env(&req.call).await?;
    }

    let update_last_reply_at = topic
        .last_reply_at
        .is_none_or(|lr| (now - lr).num_seconds() > 60);

    let entry_id = gw7::insert_discussion_entry(
        pool,
        &gw7::CreateEntryInput {
            topic_id: topic.id,
            root_topic_id: topic.root_topic_id,
            user_id: req.user_id,
            root_account_id: topic.root_account_id,
            message: &cleaned_message,
            parent_id: parent_entry_id,
            root_entry_id,
            depth,
            attachment_id: file_id,
            quoted_entry_id,
            is_anonymous_author,
            update_last_reply_at,
            now,
        },
    )
    .await
    .map_err(db_err)?;

    if !mentioned_user_ids.is_empty() {
        gw7::insert_mentions(pool, entry_id, &mentioned_user_ids, topic.root_account_id, now)
            .await
            .map_err(db_err)?;
    }

    // Post-commit side effects: enqueue DiscussionTopic::MaterializedView#update_materialized_view.
    crate::routes::discussions::entry_create::enqueue_create_materialized_view(pool, topic.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let sub_hold = topic.is_announcement()
        || compute_subscription_hold(pool, &topic, req.user_id, false).await.map_err(crate::api::Fallback::after_write)?;
    let root_topic_gcid = topic.is_root_topic().then_some(topic.group_category_id).flatten();
    gw7::create_entry_participants(
        pool,
        topic.id,
        entry_id,
        req.user_id,
        topic.root_account_id,
        root_topic_gcid,
        topic.summary_enabled,
        !sub_hold,
        now,
    )
    .await
    .map_err(db_err)?;

    if let Some(aid) = first_submission_assignment {
        // a group topic's course; checked before the entry was written
        let course = ctx.course.as_ref().ok_or(crate::api::Fallback::AFTER_WRITE)?;
        submit_first_discussion_entry(req, &topic, course, aid, None, now).await.map_err(crate::api::Fallback::after_write)?;
        // `ensure_submission` then sets the new submission's `attachment_ids`
        if !graded_attachment_ids.is_empty() {
            let Some((sub_id, _, _, att_ids)) = gw7::find_active_submission_for_user(pool, aid, req.user_id)
                .await
                .map_err(db_err)?
            else {
                return Err(crate::api::Fallback::AFTER_WRITE);
            };
            existing_graded_sub = Some((sub_id, att_ids));
        }
    }
    // `ensure_submission` with checkpoints: each due checkpoint submits, then
    // every one of them takes the entries' attachments
    for (sub_aid, at) in &checkpoint_submits {
        let course = ctx.course.as_ref().ok_or(crate::api::Fallback::AFTER_WRITE)?;
        submit_first_discussion_entry(req, &topic, course, *sub_aid, Some(*at), now).await.map_err(crate::api::Fallback::after_write)?;
        let Some((sub_id, _, _, att_ids)) =
            gw7::find_active_submission_for_user(pool, *sub_aid, req.user_id).await.map_err(db_err)?
        else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        checkpoint_existing.push((sub_id, att_ids));
    }
    for (sub_id, current_att_ids) in &checkpoint_existing {
        gw7::sync_discussion_submission_attachments(pool, topic.id, req.user_id, *sub_id, current_att_ids.as_deref(), now)
            .await
            .map_err(db_err)?;
        gw7::ensure_submission_attachment_associations(pool, *sub_id, topic.root_account_id, &graded_attachment_ids, now)
            .await
            .map_err(db_err)?;
    }
    if let Some((sub_id, current_att_ids)) = existing_graded_sub {
        gw7::sync_discussion_submission_attachments(
            pool,
            topic.id,
            req.user_id,
            sub_id,
            current_att_ids.as_deref(),
            now,
        )
        .await
        .map_err(db_err)?;
        gw7::ensure_submission_attachment_associations(pool, sub_id, topic.root_account_id, &graded_attachment_ids, now)
            .await
            .map_err(db_err)?;
    }

    if root_entry_id.is_some() && (topic.assignment_id.is_some() || topic.todo_date.is_some()) {
        gw7::touch_topic_participant_users(pool, topic.id, now)
            .await
            .map_err(db_err)?;
    }

    let course_short = match &ctx.course {
        Some(c) => gw12::course_short_name(pool, c.id).await.map_err(db_err)?,
        None => None,
    };
    let ctx_short_name = match topic.context_type.as_str() {
        // `Course#short_name` is `course_code`.
        "Course" => course_short.as_deref().unwrap_or(""),
        "Group" => ctx.group.as_ref().and_then(|g| g.name.as_deref()).unwrap_or(""),
        _ => "",
    };
    let user_ids_can_see: Option<Vec<i64>> = if topic.require_initial_post
        && (stream_recipients.is_some() || !mentioned_user_ids.is_empty())
    {
        let cid = (topic.context_type == "Course").then_some(topic.context_id);
        Some(
            gw7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, cid)
                .await
                .map_err(db_err)?,
        )
    } else {
        None
    };

    if !mentioned_user_ids.is_empty() {
        if let Some(se) = gw7::stream_entry_by_id(pool, entry_id).await.map_err(db_err)? {
            let entry_yaml = build_entry_stream_item_yaml(
                &se,
                topic.title.as_deref(),
                user_ids_can_see.as_deref(),
                ctx_short_name,
            );
            let mut read_states = std::collections::HashMap::new();
            read_states.insert(req.user_id, "read".to_string());
            gw7::upsert_discussion_entry_stream_item(
                pool,
                entry_id,
                &topic.context_type,
                topic.context_id,
                &entry_yaml,
                &mentioned_user_ids,
                &read_states,
                now,
            )
            .await
            .map_err(db_err)?;
        }
    }

    if let Some(recips) = stream_recipients {
        if !recips.is_empty() {
            let mut fresh_topic = gdisc::find_topic(pool, topic.id)
                .await
                .map_err(db_err)?
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            // Rails builds the stream item from the topic it loaded before the
            // entry's `update_topic` (`update_all`), as the REST create does
            fresh_topic.updated_at = topic.updated_at;
            fresh_topic.last_reply_at = topic.last_reply_at;
            if let Some(extra) = gw7::stream_topic_extra(pool, topic.id).await.map_err(db_err)? {
                let (total_root, latest_entries) = gw7::latest_root_entries_for_stream(pool, topic.id, 3)
                    .await
                    .map_err(db_err)?;
                let topic_att = match fresh_topic.attachment_id {
                    Some(att_id) => gw7::topic_attachment_summary(pool, att_id)
                        .await
                        .map_err(db_err)?,
                    None => None,
                };
                let yaml = build_topic_stream_item_yaml_ext(
                    &fresh_topic,
                    &extra,
                    total_root,
                    &latest_entries,
                    ctx_short_name,
                    user_ids_can_see.as_deref(),
                    topic_att.as_ref().map(|(id, name)| (*id, name.as_deref())),
                    crate::routes::graphql::StreamTimes::Loaded,
                );
                let read_states = gw7::topic_participant_read_states(pool, topic.id, &recips)
                    .await
                    .map_err(db_err)?;
                gw7::upsert_discussion_topic_stream_item(
                    pool,
                    topic.id,
                    &topic.context_type,
                    topic.context_id,
                    &yaml,
                    &recips,
                    &read_states,
                    now,
                )
                .await
                .map_err(db_err)?;
            }
        }
    }

    if let Some(course_id) = module_action_course {
        crate::routes::discussions::module_action::context_module_action(
            &req.call.ctx,
            course_id,
            req.user_id,
            &module_contents,
            crate::routes::discussions::module_action::ModuleAction::Contributed,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }

    // `has_a_broadcast_policy`'s `after_transaction_commit`
    if let Some(b) = broadcast {
        b.send(pool, &crate::notifications::base_url(&req.call.ctx), entry_id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    // `prep_page_view_for_create_discussion_entry`: an answer without errors
    // logs `log_asset_access(topic, "topics", "topics", "participate")`
    if page_view {
        log_topic_participate(req, &topic, &ctx, now).await.map_err(crate::api::Fallback::after_write)?;
    }

    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&entry], "read", true, true, apollo)
        .await
        .map_err(crate::api::Fallback::after_write)?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    payload.insert("mySubAssignmentSubmissions".into(), my_sub_assignment_submissions(req, &ctx, effective_assignment_id, apollo).await?);
    payload.insert("errors".into(), Value::Null);
    typename(&mut payload, apollo, "CreateDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("createDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `DiscussionTopic#ensure_particular_submission` for a student's first entry:
/// `assignment.submit_homework(user, submission_type: "discussion_topic",
/// submitted_at: <earliest active entry>)`, then the submission save jobs.
async fn submit_first_discussion_entry(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    course: &gdisc::CourseMetaRow,
    assignment_id: i64,
    submitted_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let submitted_at = match submitted_at {
        Some(at) => Some(at),
        None => gw12::user_entry_stats(pool, topic.id, req.user_id).await.map_err(db_err)?.0,
    };
    let (due_at, post_manually) = gw12::assignment_due_and_post_manually(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: CreateDiscussionEntry graded topic"))?;
    let env = flag_env(&req.call).await?;
    let acct = canvas_flags::Target::account(&env, course.account_id)
        .await
        .map_err(db_err)?;
    let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
    let ek = crate::routes::submissions::sub_encryption_key(&req.call)?.to_string();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some("discussion_topic"),
        body: None,
        url: None,
        // `ensure_submission` then sets the entries' attachment ids (none on a first
        // entry: the caller falls back otherwise), `""`
        attachment_ids: Some(Vec::new()),
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: due_at,
        post_manually,
        discussion_checkpoints_enabled: checkpoints,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&req.call.ctx, sg::submit_homework(pool, assignment_id, req.user_id, &opts, now))
        .await?
        .map_err(|_| Fallback::after_write(Fallback("graphql: CreateDiscussionEntry graded topic submit_homework")))?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course.id, &res.all_sub_ids, now).await
}

/// `ensure_submission`'s checkpoint branch, before the entry is written: which
/// checkpoints this entry makes due (`reply_to_topic` on a first top-level
/// entry, `reply_to_entry` once there are enough replies), split into new
/// submissions and existing ones.
#[allow(clippy::too_many_arguments)]
async fn plan_checkpoint_submissions(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    course_account_id: i64,
    parent_id: i64,
    top_level: bool,
    now: NaiveDateTime,
    submits: &mut Vec<(i64, NaiveDateTime)>,
    existing: &mut Vec<(i64, Option<String>)>,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let acct = canvas_flags::Target::account(&env, course_account_id)
        .await
        .map_err(db_err)?;
    if !env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false) {
        // the parent itself submits without the flag
        return Err(Fallback("graphql: CreateDiscussionEntry checkpoints without flag"));
    }
    let (top_min, replies, reply_min) =
        gw7::user_entry_checkpoint_stats(pool, topic.id, req.user_id).await.map_err(db_err)?;
    // this entry, created at `now`, joins the counts
    let (top_min, replies, reply_min) = if top_level {
        (top_min.or(Some(now)), replies, reply_min)
    } else {
        (top_min, replies + 1, reply_min.or(Some(now)))
    };
    for cp in gw12::ordered_checkpoints(pool, parent_id).await.map_err(db_err)? {
        let at = match cp.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => top_min,
            Some("reply_to_entry") => {
                (replies > 0 && replies >= i64::from(topic.reply_to_entry_required_count)).then_some(reply_min).flatten()
            }
            _ => return Err(Fallback("graphql: CreateDiscussionEntry checkpoint tag")),
        };
        let Some(at) = at else { continue };
        if cp.only_visible_to_overrides
            || gw7::has_active_overrides_for_assignment(pool, cp.id).await.map_err(db_err)?
            || gw7::has_context_module_tags_for_assignment(pool, cp.id).await.map_err(db_err)?
        {
            return Err(Fallback("graphql: CreateDiscussionEntry checkpoint overrides or tags"));
        }
        match gw7::find_active_submission_for_user(pool, cp.id, req.user_id).await.map_err(db_err)? {
            Some((sub_id, Some(st), ws, att_ids)) if st == "discussion_topic" && ws != "unsubmitted" => {
                existing.push((sub_id, att_ids));
            }
            _ => {
                let meta = sg::load_assignment_submit_meta(pool, cp.id)
                    .await
                    .map_err(db_err)?
                    .ok_or(Fallback("graphql: CreateDiscussionEntry checkpoint"))?;
                if meta.turnitin_enabled || meta.has_tool_lookup || meta.has_asset_processors {
                    return Err(Fallback("graphql: CreateDiscussionEntry graded topic plagiarism"));
                }
                submits.push((cp.id, at));
            }
        }
    }
    Ok(())
}

/// `my_sub_assignment_submissions`: a checkpointed topic's sub assignment
/// submissions for a user with a student enrollment in the course. Rails
/// reads `sub_assignment_submissions.active.where(user_id:)` with no ORDER BY;
/// like `GetDiscussionQuery`'s connection, this orders by id (at most two
/// rows, written reply_to_topic first).
async fn my_sub_assignment_submissions(
    req: &GqlRequest,
    ctx: &super::ops_discussions::ResolvedContext,
    assignment_id: Option<i64>,
    apollo: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (Some(aid), Some(course)) = (assignment_id, ctx.course.as_ref()) else {
        return Ok(json!([]));
    };
    let Some(asgn) = gw7::find_graded_topic_assignment(pool, aid).await.map_err(db_err)? else {
        return Ok(json!([]));
    };
    if !asgn.has_sub_assignments || !gw7::user_has_student_enrollment(pool, course.id, req.user_id).await.map_err(db_err)? {
        return Ok(json!([]));
    }
    let rows = gdisc::sub_assignment_submissions_for_user(pool, aid, req.user_id).await.map_err(db_err)?;
    Ok(Value::Array(
        rows.iter()
            .map(|r| {
                let mut m = Map::new();
                m.insert("id".into(), Value::String(encode_relay_id("Submission", r.id)));
                m.insert("_id".into(), Value::String(r.id.to_string()));
                m.insert("submissionStatus".into(), json!(super::ops_discussions::compute_submission_status(r)));
                m.insert("subAssignmentTag".into(), json!(r.sub_assignment_tag));
                m.insert("cachedDueDate".into(), super::helpers::opt_iso8601(r.cached_due_date));
                m.insert("submittedAt".into(), super::helpers::opt_iso8601(r.submitted_at));
                typename(&mut m, apollo, "Submission");
                Value::Object(m)
            })
            .collect(),
    ))
}

#[cfg(test)]
mod mention_tests {
    use super::ruby_integer_cast;

    #[test]
    fn integer_cast_matches_active_model() {
        // `User.where(id: [...]).to_sql` in Rails: IN (8, 9, 1000, -3, 0, 7, 12, 1, 3, 1)
        let got: Vec<Option<i64>> = ["8", " 9x", "1_000", "-3", "abc", "", "99999999999999999999", "0x1A", "+7", " \t12", "1__2", "3.9", "1e3"]
            .iter()
            .map(|s| ruby_integer_cast(s))
            .collect();
        assert_eq!(
            got,
            [Some(8), Some(9), Some(1000), Some(-3), None, None, None, Some(0), Some(7), Some(12), Some(1), Some(3), Some(1)]
        );
    }
}
