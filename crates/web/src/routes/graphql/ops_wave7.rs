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
use super::helpers::{data_response, encode_relay_id, root_field_error};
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
    let sort_order: Option<Option<&str>> = match vars.get("sortOrder") {
        None => None,
        Some(Value::String(s)) => Some(Some(s.as_str())),
        Some(_) => Some(None),
    };
    let expanded = match vars.get("expanded") {
        None => None,
        // a `Boolean`, already coerced
        Some(v) => Some(v.as_bool()),
    };
    let summary_enabled: Option<Option<bool>> = match vars.get("summaryEnabled") {
        None => None,
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(_) => Some(None),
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
    let (can_read, can_read_as_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let t = facts.coursework.discussion_topics.get(&topic.id);
            (
                t.is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read")),
                t.is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read_as_admin")),
            )
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return root_field_error(req, "updateDiscussionTopicParticipant", "insufficient permission");
    }
    if matches!(sort_order, Some(None)) {
        return Err(Fallback::raised(
            "ActiveRecord::NotNullViolation",
            "PG::NotNullViolation: ERROR:  null value in column \"sort_order\" of relation \"discussion_topic_participants\" violates not-null constraint".into(),
        ));
    }
    if matches!(summary_enabled, Some(None)) {
        return Err(Fallback::raised(
            "ActiveRecord::NotNullViolation",
            "PG::NotNullViolation: ERROR:  null value in column \"summary_enabled\" of relation \"discussion_topic_participants\" violates not-null constraint".into(),
        ));
    }
    let sort_order = sort_order.flatten();
    let summary_enabled = summary_enabled.flatten();
    let mut part = match gdisc::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(db_err)?
    {
        Some(p) => p,
        // `update_or_create_participant` builds the row, then sets the input
        None => {
            let default_subscribed = default_topic_participant_subscribed(
                pool,
                &topic,
                &ctx,
                req.user_id,
                can_read_as_admin,
            )
            .await?;
            apply_topic_offset(req, &topic, false, default_subscribed, 0).await?;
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

/// `DiscussionTopic#initial_post_required?(user, session)` for `subscription_hold`.
async fn initial_post_required_for_user(
    pool: &canvas_db::PgPool,
    topic: &gdisc::DiscussionTopicFullRow,
    ctx: &super::ops_discussions::ResolvedContext,
    user_id: i64,
    can_read_as_admin: bool,
) -> Result<bool, Fallback> {
    if !topic.require_initial_post || can_read_as_admin {
        return Ok(false);
    }
    let mut check_ids = vec![user_id];
    if let Some(course) = &ctx.course {
        let obs = gdisc::observer_associated_user_ids(pool, course.id, user_id)
            .await
            .map_err(db_err)?;
        check_ids.extend(obs);
        if gdisc::course_admin_enrollment_user_ids(pool, course.id, &check_ids)
            .await
            .map_err(db_err)?
        {
            return Ok(false);
        }
    }
    let has_posted = gdisc::user_has_active_entry_in_topic(pool, topic.id, &check_ids)
        .await
        .map_err(db_err)?;
    Ok(!has_posted)
}

/// `current_user == user && !subscription_hold(current_user, nil)` when building a new topic participant.
async fn default_topic_participant_subscribed(
    pool: &canvas_db::PgPool,
    topic: &gdisc::DiscussionTopicFullRow,
    ctx: &super::ops_discussions::ResolvedContext,
    user_id: i64,
    can_read_as_admin: bool,
) -> Result<bool, Fallback> {
    if topic.user_id != Some(user_id) {
        return Ok(false);
    }
    let ipr = initial_post_required_for_user(pool, topic, ctx, user_id, can_read_as_admin).await?;
    let hold = compute_subscription_hold(pool, topic, user_id, ipr).await?;
    Ok(!hold)
}

/// `DiscussionTopic#update_or_create_participant(current_user:, offset:)` plan:
/// returns `(exists, default_subscribed)`.
async fn topic_participant_plan(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
) -> Result<(bool, bool), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let exists = gdisc::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(db_err)?
        .is_some();
    if exists || topic.user_id != Some(req.user_id) {
        return Ok((exists, false));
    }
    let ctx = resolve_topic_context(pool, topic).await?;
    let can_read_as_admin = if topic.require_initial_post {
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
        let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let cw = CourseworkScope {
            discussion_topics: topic_ids,
            assignments,
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                facts
                    .coursework
                    .discussion_topics
                    .get(&topic.id)
                    .is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read_as_admin"))
            })
            .await
            .map_err(db_err)?
    } else {
        false
    };
    let sub = default_topic_participant_subscribed(pool, topic, &ctx, req.user_id, can_read_as_admin).await?;
    Ok((false, sub))
}

async fn apply_topic_offset(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    exists: bool,
    default_subscribed: bool,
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
            default_subscribed,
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
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'grants_right?' for nil".into(),
        ));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'grants_right?' for nil".into(),
        ));
    };
    Ok(Some((entry, topic)))
}

/// `Mutations::UpdateDiscussionEntriesReadState` for one or more active entries.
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
    let mut topics: std::collections::HashMap<i64, gdisc::DiscussionTopicFullRow> =
        std::collections::HashMap::new();
    let mut topic_groups: Vec<(i64, Vec<usize>)> = Vec::new();
    for (idx, e) in entries.iter().enumerate() {
        let Some(tid) = e.discussion_topic_id else {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'grants_right?' for nil".into(),
            ));
        };
        if !topics.contains_key(&tid) {
            let Some(t) = gdisc::find_topic(pool, tid).await.map_err(db_err)? else {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'grants_right?' for nil".into(),
                ));
            };
            topics.insert(tid, t);
            topic_groups.push((tid, vec![idx]));
        } else if let Some((_, idxs)) = topic_groups.iter_mut().find(|(id, _)| *id == tid) {
            idxs.push(idx);
        }
    }
    for (tid, idxs) in &topic_groups {
        let refs: Vec<&gdisc::DiscussionEntryFullRow> = idxs.iter().map(|&i| &entries[i]).collect();
        if view_entries(req, &topics[tid], &refs, "read", false, false, apollo)
            .await?
            .is_none()
        {
            return root_field_error(req, "updateDiscussionEntriesReadState", "not found");
        }
    }
    let first_topic = &topics[&topic_groups[0].0];
    let (exists, default_subscribed) = topic_participant_plan(req, first_topic).await?;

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
        first_topic,
        exists,
        default_subscribed,
        if read { -changed_count } else { changed_count },
    )
    .await?;

    let mut ordered_nodes: Vec<Option<Value>> = vec![None; entries.len()];
    for (tid, idxs) in &topic_groups {
        let refs: Vec<&gdisc::DiscussionEntryFullRow> = idxs.iter().map(|&i| &entries[i]).collect();
        let Some(group_nodes) = view_entries(req, &topics[tid], &refs, "read", true, false, apollo)
            .await
            .map_err(crate::api::Fallback::after_write)?
        else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        for (&idx, node) in idxs.iter().zip(group_nodes) {
            ordered_nodes[idx] = Some(node);
        }
    }
    let nodes: Vec<Value> = ordered_nodes.into_iter().flatten().collect();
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
    // `PostgresTimeoutFieldExtension` wraps every mutation in a DB transaction,
    // so an execution error or `NoMethodError` rolls back earlier writes.
    if rating.is_some()
        && view_entries(req, &topic, &[&entry], "rate", false, true, apollo).await?.is_none()
    {
        return root_field_error(req, "updateDiscussionEntryParticipant", "insufficient permissions");
    }
    let existing_part = gdisc::entry_participants_for_user(pool, &[entry.id], req.user_id)
        .await
        .map_err(db_err)?
        .remove(&entry.id);
    if report_type.as_deref().is_some_and(|rt| {
        existing_part.as_ref().and_then(|p| p.report_type.as_deref()) == Some(rt)
    }) {
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'first' for nil".into(),
        ));
    }
    let read_plan = if let Some(r) = read {
        let state = if r { "read" } else { "unread" };
        let current = existing_part
            .as_ref()
            .map_or_else(|| "unread", |p| p.workflow_state.as_str());
        if current != state {
            Some((r, state, topic_participant_plan(req, &topic).await?))
        } else {
            None
        }
    } else {
        None
    };

    if let Some((read, state, (exists, default_subscribed))) = read_plan {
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
            apply_topic_offset(req, &topic, exists, default_subscribed, if read { -1 } else { 1 }).await?;
        }
    }

    if let Some(r) = rating {
        if gw7::change_rating(pool, entry.id, req.user_id, entry.root_account_id, r)
            .await
            .map_err(db_err)?
        {
            let now = req.call.ctx.clock.now_naive();
            gw7::ensure_materialized_view(pool, topic.id, now)
                .await
                .map_err(db_err)?;
            crate::routes::discussions::entry_create::enqueue_create_materialized_view(pool, topic.id, now)
                .await
                .map_err(Fallback::after_write)?;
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
    let Some(mut nodes) = view_entries(req, &topic, &[&entry], "read", true, true, apollo)
        .await
        .map_err(crate::api::Fallback::after_write)?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    typename(&mut payload, apollo, "UpdateDiscussionEntryParticipantPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntryParticipant".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `Nokogiri::HTML.fragment(message).search("[data-mention]").pluck("data-mention")`
/// on the sanitized message, as `User.where(id:)` casts them: a value that
/// doesn't start like a number, or is past the integer range, matches no user.
pub(super) fn extract_data_mention_ids(sanitized_html: &str) -> Result<Vec<i64>, Fallback> {
    if !sanitized_html.contains("data-mention") {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    match canvas_a11y::user_content::attribute_values(sanitized_html, "data-mention") {
        Ok(values) => {
            for v in values {
                let raw = v.rsplit_once('~').map_or(v.as_str(), |(_, local)| local);
                if let Some(uid) = ruby_integer_cast(raw) {
                    if !ids.contains(&uid) {
                        ids.push(uid);
                    }
                }
            }
        }
        Err(_) => {
            for uid in canvas_a11y::user_content::extract_discussion_mention_ids(sanitized_html) {
                if uid > 0 && !ids.contains(&uid) {
                    ids.push(uid);
                }
            }
        }
    }
    Ok(ids)
}

/// `ActiveModel::Type::Integer` on a string: `nil` unless it matches
/// `/\A\s*[+-]?\d/`, else `String#to_i` (digits with single underscores);
/// out of range is `nil` too.
pub(super) fn ruby_integer_cast(s: &str) -> Option<i64> {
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
    times: StreamTimes<'_>,
) -> String {
    let shared_stamp = Some(entry.created_at).filter(|c| *c == entry.updated_at);
    let mut tw = TimeWriter { style: times, zone_written: false, shared_stamp, anchors: 0, zone_anchor: 0, stamp_anchor: 0 };
    let mut out = String::with_capacity(1024);
    out.push_str("---\n");
    let _ = writeln!(out, "id: {}", entry.id);
    let msg = entry.message.as_deref().map(truncate_4k_bytes);
    push_yaml_opt_str(&mut out, "", "message", msg);
    push_yaml_opt_i64(&mut out, "", "discussion_topic_id", entry.discussion_topic_id);
    push_yaml_opt_i64(&mut out, "", "user_id", entry.user_id);
    push_yaml_opt_i64(&mut out, "", "parent_id", entry.parent_id);
    tw.push(&mut out, "", "created_at", Some(entry.created_at));
    tw.push(&mut out, "", "updated_at", Some(entry.updated_at));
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
        Some(s) => out.push_str(&yaml_keyed_str(indent, key, s)),
    }
}

/// `key: s` as Psych writes it in a block mapping at `indent` (two spaces
/// a level), a long plain value folded at libyaml's width.
fn yaml_keyed_str(indent: &str, key: &str, s: &str) -> String {
    use canvas_core::yaml::Value;
    let depth = indent.len() / 2;
    let mut v = Value::Hash(vec![(Value::Str(key.to_string()), Value::Str(s.to_string()))]);
    for _ in 0..depth {
        v = Value::Hash(vec![(Value::Str("p".to_string()), v)]);
    }
    canvas_core::yaml::encode(&v).split_inclusive('\n').skip(1 + depth).collect()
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
    /// An assignment saved its linked topic and touched different fields
    /// before serialization. Timestamps use the loaded record's zone.
    Assignment { edited: bool },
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
        None,
    )
}

/// A REST save leads with the attributes the controller and callbacks
/// have already touched. The remaining keys follow database column order.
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
    update: Option<&crate::api::Params>,
) -> String {
    // An assignment save touches these before serializing its topic.
    const ASSIGNMENT: &[&str] = &[
        "assignment_id", "message", "title", "updated_at", "workflow_state",
        "reply_to_entry_required_count", "context_type", "context_code", "discussion_type",
        "old_assignment_id", "lock_at", "delayed_post_at", "unlock_at", "edited_at",
    ];
    let leading = match (times, update) {
        (StreamTimes::Assignment { edited: true }, _) => ASSIGNMENT.to_vec(),
        (StreamTimes::Assignment { edited: false }, _) => ASSIGNMENT[..6].to_vec(),
        (_, Some(params)) if !topic.is_announcement() && topic.assignment_id.is_some()
            && params.boolean("published") && !params.has("message") && !params.has("title") => {
            vec!["context_id", "unlock_at", "delayed_post_at", "lock_at", "workflow_state",
                 "last_reply_at", "posted_at", "reply_to_entry_required_count"]
        }
        (_, Some(params)) => update_leading(topic.is_announcement(), params),
        _ => Vec::new(),
    };
    topic_stream_yaml_ordered(topic, extra, total_root_entries, entries, context_short_name,
        user_ids_can_see, attachment, times, &leading)
}

/// The attributes a REST topic update touches before its save, in the
/// order `attributes` lists them.
fn update_leading(announcement: bool, params: &crate::api::Params) -> Vec<&'static str> {
    let changed_sections = params.has("specific_sections");
    let changed_lock = announcement && params.has("lock_at");
    let activated = announcement
        && !params.has("title")
        && !params.has("message")
        && (params.has("delayed_post_at") || params.has("unlock_at"));
    let mut lead = vec!["context_id"];
    if changed_sections {
        lead.push("is_section_specific");
    }
    if announcement {
        lead.push("editor_id");
    }
    if changed_lock {
        lead.push("lock_at");
    }
    lead.push("unlock_at");
    if announcement {
        lead.push("delayed_post_at");
    }
    if activated {
        lead.extend(["workflow_state", "locked"]);
    }
    if !changed_lock {
        lead.push("lock_at");
    }
    if activated {
        lead.push("reply_to_entry_required_count");
    }
    if announcement && !activated {
        if changed_lock {
            lead.extend(["workflow_state", "locked"]);
        }
        if params.has("title") {
            lead.push("title");
        }
        if params.has("message") {
            lead.push("message");
        }
        if !changed_lock {
            lead.push("workflow_state");
        }
        lead.extend(["reply_to_entry_required_count", "context_code", "discussion_type", "message",
            "assignment_id", "edited_at", "context_type", "title", "id"]);
    }
    // a key listed twice keeps its first position
    let mut seen = std::collections::HashSet::new();
    lead.retain(|k| seen.insert(*k));
    lead
}

/// Active Record emits attributes accessed before the save first, then
/// the remaining columns in schema order. Order before rendering so
/// Psych's shared Time.zone anchor is attached to the first time value.
#[allow(clippy::too_many_arguments)]
pub(super) fn topic_stream_yaml_ordered(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
    leading: &[&str],
) -> String {
    let shared_stamp = Some(topic.created_at).filter(|c| *c == topic.updated_at);
    let mut tw = TimeWriter { style: times, zone_written: false, shared_stamp, anchors: 0, zone_anchor: 0, stamp_anchor: 0 };
    let mut out = String::with_capacity(2048);
    out.push_str("---\n");
    enum Field<'a> {
        Text(Option<&'a str>),
        Number(Option<i64>),
        Flag(bool),
        Time(Option<NaiveDateTime>),
    }
    use Field::*;
    let kind = if topic.is_announcement() { "Announcement" } else { "DiscussionTopic" };
    let mut fields = [
        ("id", Number(Some(topic.id))),
        ("title", Text(topic.title.as_deref())),
        ("message", Text(topic.message.as_deref())),
        ("context_id", Number(Some(topic.context_id))),
        ("context_type", Text(Some(&topic.context_type))),
        ("type", Text(Some(kind))),
        ("user_id", Number(topic.user_id)),
        ("workflow_state", Text(Some(&topic.workflow_state))),
        ("last_reply_at", Time(topic.last_reply_at)),
        ("created_at", Time(Some(topic.created_at))),
        ("updated_at", Time(Some(topic.updated_at))),
        ("delayed_post_at", Time(topic.delayed_post_at)),
        ("posted_at", Time(topic.posted_at)),
        ("assignment_id", Number(topic.assignment_id)),
        ("attachment_id", Number(topic.attachment_id)),
        ("deleted_at", Time(topic.deleted_at)),
        ("root_topic_id", Number(topic.root_topic_id)),
        ("could_be_locked", Flag(topic.could_be_locked)),
        ("cloned_item_id", Number(topic.cloned_item_id)),
        ("context_code", Text(extra.context_code.as_deref())),
        ("position", Number(extra.position.map(i64::from))),
        ("migration_id", Text(extra.migration_id.as_deref())),
        ("old_assignment_id", Number(extra.old_assignment_id)),
        ("subtopics_refreshed_at", Time(extra.subtopics_refreshed_at)),
        ("last_assignment_id", Number(extra.last_assignment_id)),
        ("external_feed_id", Number(extra.external_feed_id)),
        ("editor_id", Number(topic.editor_id)),
        ("podcast_enabled", Flag(topic.podcast_enabled)),
        ("podcast_has_student_posts", Flag(topic.podcast_has_student_posts)),
        ("require_initial_post", Flag(topic.require_initial_post)),
        ("discussion_type", Text(topic.discussion_type.as_deref())),
        ("lock_at", Time(topic.lock_at)),
        ("pinned", Flag(topic.pinned)),
        ("locked", Flag(topic.locked)),
        ("group_category_id", Number(topic.group_category_id)),
        ("allow_rating", Flag(topic.allow_rating)),
        ("only_graders_can_rate", Flag(topic.only_graders_can_rate)),
        ("sort_by_rating", Flag(topic.sort_by_rating)),
        ("todo_date", Time(topic.todo_date)),
        ("is_section_specific", Flag(topic.is_section_specific)),
        ("root_account_id", Number(Some(topic.root_account_id))),
        ("anonymous_state", Text(topic.anonymous_state.as_deref())),
        ("is_anonymous_author", Flag(topic.is_anonymous_author)),
        ("reply_to_entry_required_count", Number(Some(i64::from(topic.reply_to_entry_required_count)))),
        ("unlock_at", Time(topic.unlock_at)),
        ("only_visible_to_overrides", Flag(topic.only_visible_to_overrides)),
        ("summary_enabled", Flag(topic.summary_enabled)),
        ("edited_at", Time(topic.edited_at)),
        ("sort_order", Text(Some(&topic.sort_order))),
        ("sort_order_locked", Flag(topic.sort_order_locked)),
        ("expanded", Flag(topic.expanded)),
        ("expanded_locked", Flag(topic.expanded_locked)),
    ];
    if !leading.is_empty() {
        fields.sort_by_key(|(key, _)| leading.iter().position(|k| k == key).unwrap_or(usize::MAX));
    }
    for (key, field) in fields {
        match field {
            Text(v) => push_yaml_opt_str(&mut out, "", key, v),
            Number(v) => push_yaml_opt_i64(&mut out, "", key, v),
            Time(v) => tw.push(&mut out, "", key, v),
            Flag(v) => { let _ = writeln!(out, "{key}: {v}"); }
        }
    }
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

/// Optional `relay_or_legacy_id_prepare_func` variable for `CreateDiscussionEntry`.
fn prepared_opt_id(
    req: &GqlRequest,
    val: Option<&Value>,
    expected_type: &str,
    field: &str,
) -> Result<Option<i64>, Outcome> {
    let Some(raw) = val.filter(|v| !v.is_null()).map(super::helpers::id_text) else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    super::helpers::prepared_find_id(req, &raw, expected_type, field).map(Some)
}

/// `Mutations::CreateDiscussionEntry`, then the controller's
/// `prep_page_view_for_create_discussion_entry`: its
/// `DiscussionTopic.find(raw id)` casts the variable, so for a relay id it
/// finds no row and raises after the mutation ran (Rails' API 404).
async fn create_discussion_entry(req: &GqlRequest, apollo: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    // `GraphQLController#prep_page_view_for_create_discussion_entry`:
    // `return unless params[:operationName] == "CreateDiscussionEntry"`
    let check_pv = req.call.params.get("operationName") == Some("CreateDiscussionEntry");
    let pv_topic = if check_pv {
        match req
            .variables
            .get("discussionTopicId")
            .filter(|v| !v.is_null())
            .map(super::helpers::id_text)
        {
            Some(raw) => match crate::api::find::find_id(&raw)? {
                Some(id) => gdisc::find_topic(pool, id).await.map_err(db_err)?,
                None => None,
            },
            None => None,
        }
    } else {
        None
    };
    let out = create_discussion_entry_as(req, apollo, pv_topic.as_ref()).await;
    match out {
        Ok(_) if check_pv && pv_topic.is_none() => Ok(req.call.error(crate::api::ApiError::NotFound)),
        out => out,
    }
}

/// [`create_discussion_entry`]'s mutation; `pv_topic` is the topic resolved by
/// `prep_page_view_for_create_discussion_entry` for `log_asset_access`.
async fn create_discussion_entry_as(
    req: &GqlRequest,
    apollo: bool,
    pv_topic: Option<&gdisc::DiscussionTopicFullRow>,
) -> Outcome {
    let Some(raw_topic_id) = super::helpers::var_id(&req.variables, "discussionTopicId") else {
        return required_variable(req, "discussionTopicId");
    };
    let topic_id = match super::helpers::prepared_find_id(
        req,
        &raw_topic_id,
        "DiscussionTopic",
        "createDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(Value::String(message)) = req.variables.get("message") else {
        return required_variable(req, "message");
    };
    let parent_entry_id = match prepared_opt_id(
        req,
        req.variables.get("parentEntryId"),
        "DiscussionEntry",
        "createDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let file_id = match prepared_opt_id(
        req,
        req.variables.get("fileId"),
        "Attachment",
        "createDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let quoted_entry_id = match prepared_opt_id(
        req,
        req.variables.get("quotedEntryId"),
        "DiscussionEntry",
        "createDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let is_anonymous_author = opt_bool(req, "isAnonymousAuthor")?.unwrap_or(false);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return root_field_error(req, "createDiscussionEntry", "not found");
    };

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
    if parent_entry_id.is_some() {
        let mut is_threaded = disc_type == "threaded";
        if !is_threaded {
            if let (Some(aid), Some(course)) = (effective_assignment_id, ctx.course.as_ref()) {
                let acct = canvas_flags::Target::account(&env, course.account_id)
                    .await
                    .map_err(db_err)?;
                if env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false)
                    && gw7::find_graded_topic_assignment(pool, aid)
                        .await
                        .map_err(db_err)?
                        .is_some_and(|a| a.has_sub_assignments)
                {
                    is_threaded = true;
                }
            }
        }
        if !is_threaded && gw7::topic_has_threaded_replies(pool, topic.id).await.map_err(db_err)? {
            is_threaded = true;
        }
        if !is_threaded {
            return create_entry_validation_error(
                req,
                apollo,
                "Threaded replies are not allowed in this context",
            );
        }
    }

    if !can_create {
        return create_entry_validation_error(req, apollo, "Insufficient Permissions");
    }

    let (root_entry_id, depth) = if let Some(pid) = parent_entry_id {
        let Some((p_id, p_root, p_depth)) = gw7::find_entry_for_parent(pool, topic.id, pid)
            .await
            .map_err(db_err)?
        else {
            return root_field_error(req, "createDiscussionEntry", "not found");
        };
        let d = p_depth.unwrap_or(0) + 1;
        (Some(p_root.unwrap_or(p_id)), d)
    } else {
        (None, 1)
    };

    if let Some(qid) = quoted_entry_id {
        if !gw7::entry_exists(pool, qid).await.map_err(db_err)? {
            return root_field_error(req, "createDiscussionEntry", "not found");
        }
    }

    if let Some(fid) = file_id {
        let Some(owner_id) = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)? else {
            return root_field_error(req, "createDiscussionEntry", "not found");
        };
        if owner_id != Some(req.user_id) {
            return root_field_error(req, "createDiscussionEntry", "not found");
        }
        if !can_attach {
            return create_entry_validation_error(req, apollo, "Insufficient attach permissions");
        }
    }

    // ActiveRecord validations on `entry.save!`: rescued by `ApplicationController`
    // (`include Api::V1`) as HTTP 422 (`Api::Errors::Reporter.to_hash`).
    if depth > 50 {
        return Ok(req.call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{ "field": null, "message": "Maximum entry depth reached", "error_code": "Maximum entry depth reached" }] }),
        )));
    }
    if topic.workflow_state == "deleted" {
        return Ok(req.call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{ "field": null, "message": "Requires non-deleted discussion topic", "error_code": "Requires non-deleted discussion topic" }] }),
        )));
    }

    // `Api::Html::Content.process_incoming` + `DiscussionEntry.sanitize_config` + `AttachmentAssociation`.
    let uc_req = crate::user_content::Req::from(&req.call);
    let incoming_message = crate::user_content::process_incoming(&uc_req, message).await?;
    let cleaned_message = crate::user_content::sanitize_entry(&incoming_message)?;
    let associations = crate::user_content::plan_associations(
        &uc_req,
        Some(&cleaned_message),
        &crate::user_content::Owner {
            class: "DiscussionEntry",
            id: None,
            context: Some((topic.context_type.as_str(), topic.context_id)),
            root_account_id: Some(topic.root_account_id),
            concern: None,
        },
        Some(req.user_id),
    )
    .await?;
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
    let mut first_submission_assignment: Option<(i64, Option<NaiveDateTime>)> = None;
    // The topic whose entries belong to this student's submission (`ensure_submission`
    // uses `child_topic_for(user)` for a root group topic).
    let mut submission_topic_id = topic.id;
    let mut graded_attachment_ids: Vec<i64> = Vec::new();
    // checkpoints: (sub assignment, submitted_at, effective_due_date) to submit, and existing submissions
    let mut checkpoint_submits: Vec<(i64, NaiveDateTime, Option<NaiveDateTime>)> = Vec::new();
    let mut checkpoint_existing: Vec<(i64, Option<String>)> = Vec::new();
    // `active_participants_with_visibility`: a differentiated assignment's
    // stream item goes to the students who can see it, and the admins
    let mut stream_visibility_assignment: Option<i64> = None;
    if let Some(aid) = effective_assignment_id {
        crate::routes::lti::asset_processor_entry_precheck(&req.call.ctx, topic.assignment_id, topic.root_account_id, Some(req.user_id))
            .await.inspect_err(|_| super::raised::note_entry_raise(&topic.context_type, topic.context_id))?;
        if let Some(asgn) = gw7::find_graded_topic_assignment(pool, aid)
            .await
            .map_err(db_err)?
        {
            let differentiated = asgn.only_visible_to_overrides
                || gw7::has_active_overrides_for_assignment(pool, aid)
                    .await
                    .map_err(db_err)?;
            if differentiated {
                stream_visibility_assignment = topic.assignment_id;
            }
            if is_student_participant {
                let student_visible = if let Some(course) = ctx.course.as_ref() {
                    !differentiated
                        || canvas_db::modules_rows::visible_assignment_ids_for_students(
                            pool,
                            course.id,
                            &[req.user_id],
                        )
                        .await
                        .map_err(db_err)?
                        .contains(&aid)
                } else {
                    false
                };
                if student_visible {
                    if topic.is_root_topic() {
                        if let Some(child_id) = gw7::child_topic_for_user(pool, topic.id, req.user_id)
                            .await
                            .map_err(db_err)?
                        {
                            submission_topic_id = child_id;
                        }
                    }
                    let mut att_ids = gw7::user_entry_attachment_ids(pool, submission_topic_id, req.user_id)
                        .await
                        .map_err(db_err)?;
                    if submission_topic_id == topic.id {
                        att_ids.extend(file_id);
                    }
                    att_ids.sort_unstable();
                    graded_attachment_ids = att_ids;

                    let use_checkpoints = if asgn.has_sub_assignments {
                        if let Some(course) = ctx.course.as_ref() {
                            let acct = canvas_flags::Target::account(&env, course.account_id)
                                .await
                                .map_err(db_err)?;
                            env.feature_enabled(&acct, "discussion_checkpoints")
                                .await
                                .unwrap_or(false)
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if use_checkpoints {
                        let course = ctx.course.as_ref().unwrap();
                        plan_checkpoint_submissions(
                            req,
                            &topic,
                            submission_topic_id,
                            course.id,
                            aid,
                            parent_entry_id.is_none(),
                            now,
                            &mut checkpoint_submits,
                            &mut checkpoint_existing,
                        )
                        .await?;
                    } else if ctx.course.is_some() {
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
                                if let Some(meta) = sg::load_assignment_submit_meta(pool, aid)
                                    .await
                                    .map_err(db_err)?
                                {
                                    if meta.turnitin_enabled || meta.has_tool_lookup {
                                        return Err(Fallback("graphql: CreateDiscussionEntry graded topic plagiarism"));
                                    }
                                    let eff_due = if differentiated {
                                        gw7::submission_cached_due_date(pool, aid, req.user_id)
                                            .await
                                            .map_err(db_err)?
                                            .flatten()
                                    } else {
                                        None
                                    };
                                    first_submission_assignment = Some((aid, eff_due));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // `DiscussionEntry#context_module_action` (after_save, inline in test mode):
    // `DiscussionTopic#context_module_action(user, :contributed)` defers to
    // `root_topic` for group child topics and updates topic + assignment tags.
    let module_topic_id = topic.root_topic_id.unwrap_or(topic.id);
    let mut module_contents: Vec<(&str, i64)> = vec![("DiscussionTopic", module_topic_id)];
    module_contents.extend(effective_assignment_id.map(|a| ("Assignment", a)));
    let tags = canvas_db::discussions_store::context_module_tags_for_contents(pool, &module_contents)
        .await
        .map_err(db_err)?;
    let module_action_course = if !tags.is_empty() {
        if let Some(course) = ctx.course.as_ref() {
            let module_ids: Vec<i64> = tags.iter().filter_map(|t| t.1).collect();
            let modules = canvas_db::modules_rows::context_modules_by_ids(pool, &module_ids)
                .await
                .map_err(db_err)?;
            // `completion_event_callbacks`: `publish_final_grades` (an SIS
            // grade export request) only with the `grade_export` plugin on
            if modules
                .iter()
                .any(|m| m.completion_events.as_deref().is_some_and(|e| e.split(',').any(|e| e == "publish_final_grade")))
                && canvas_db::gradebook_rows::plugin_setting_enabled(pool, "grade_export").await.map_err(db_err)?
            {
                return Err(Fallback("graphql: CreateDiscussionEntry module tag"));
            }
            Some(course.id)
        } else {
            None
        }
    } else {
        None
    };
    let entry_facts = crate::notifications::EntryFacts {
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
    };
    // each `Mention`'s `Discussion Mention`, then `subscribers - [user] - mentioned_users`
    let mention_broadcast = if mentioned_user_ids.is_empty() {
        None
    } else {
        let readable = mention_readers(req, &topic, &ctx, &mentioned_user_ids).await?;
        crate::notifications::plan_mentions(
            pool,
            &crate::notifications::MentionFacts { entry: &entry_facts, mentioned: &mentioned_user_ids, readable: &readable },
        )
        .await?
    };
    let broadcast = crate::notifications::plan_entry_mentioning(pool, &entry_facts, &mentioned_user_ids).await?;
    let zone = crate::time_parse::request_zone(&req.call.ctx).await?;

    // Compute StreamItem recipients for top-level entries (`root_entry_id.is_none()`),
    // matching `DiscussionEntry` `on_create_send_to_streams` +
    // `DiscussionTopic#active_participants_with_visibility`.
    let stream_recipients: Option<Vec<i64>> = if root_entry_id.is_none() {
        let not_avail_yet = topic.unlock_at.or(topic.delayed_post_at).is_some_and(|d| d > now);
        let not_avail_anymore = topic.lock_at.is_some_and(|d| d < now);
        let unpublished = topic.workflow_state == "unpublished";
        let has_topic_overrides = gw7::has_active_overrides_for_topic(pool, topic.id)
            .await
            .map_err(db_err)?;

        let mut recips = match topic.context_type.as_str() {
            "Course" => {
                let c = ctx.course.as_ref().unwrap();
                let course_unavail = c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now);
                let admins_only = course_unavail || unpublished || not_avail_yet || not_avail_anymore;
                let mut base = if admins_only {
                    gw12::active_course_admin_ids(pool, c.id, now)
                        .await
                        .map_err(db_err)?
                } else {
                    let mut p = gw7::active_course_participant_ids(pool, c.id, now)
                        .await
                        .map_err(db_err)?;
                    if topic.is_section_specific {
                        let sids = gw7::topic_section_visibility_ids(pool, topic.id)
                            .await
                            .map_err(db_err)?;
                        p = gw10::filter_users_with_section_visibility(pool, c.id, &sids, &p)
                            .await
                            .map_err(db_err)?;
                    }
                    if let Some(author_id) = topic.user_id {
                        if !p.contains(&author_id) {
                            p.push(author_id);
                        }
                    }
                    p
                };
                if topic.assignment_id.is_some() || has_topic_overrides {
                    let mut vis = canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id)
                        .await
                        .map_err(db_err)?;
                    if let Some(aid) = stream_visibility_assignment.or(topic.assignment_id) {
                        for &uid in &base {
                            if !vis.contains(&uid)
                                && canvas_db::modules_rows::visible_assignment_ids_for_students(pool, c.id, &[uid])
                                    .await
                                    .map_err(db_err)?
                                    .contains(&aid)
                            {
                                vis.push(uid);
                            }
                        }
                    }
                    if has_topic_overrides {
                        let ov_users = gw7::topic_override_visible_user_ids(pool, topic.id, c.id)
                            .await
                            .map_err(db_err)?;
                        vis.extend(ov_users);
                    }
                    base.retain(|uid| vis.contains(uid));
                }
                base
            }
            "Group" => {
                let g = ctx.group.as_ref().unwrap();
                let mut base = gw7::active_group_participant_ids(
                    pool,
                    g.id,
                    ctx.course.as_ref().map(|c| c.id),
                    now,
                )
                .await
                .map_err(db_err)?;
                if let Some(author_id) = topic.user_id {
                    if !base.contains(&author_id) {
                        base.push(author_id);
                    }
                }
                if let Some(c) = ctx.course.as_ref() {
                    if topic.assignment_id.is_some() || has_topic_overrides {
                        let mut vis = canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id)
                            .await
                            .map_err(db_err)?;
                        if let Some(aid) = stream_visibility_assignment.or(topic.assignment_id) {
                            for &uid in &base {
                                if !vis.contains(&uid)
                                    && canvas_db::modules_rows::visible_assignment_ids_for_students(pool, c.id, &[uid])
                                        .await
                                        .map_err(db_err)?
                                        .contains(&aid)
                                {
                                    vis.push(uid);
                                }
                            }
                        }
                        if has_topic_overrides {
                            let ov_users = gw7::topic_override_visible_user_ids(pool, topic.id, c.id)
                                .await
                                .map_err(db_err)?;
                            vis.extend(ov_users);
                        }
                        base.retain(|uid| vis.contains(uid));
                    }
                }
                base
            }
            _ => unreachable!("resolve_topic_context accepts only Course and Group topics"),
        };
        if (now - topic.created_at) > chrono::Duration::days(14) {
            let mut recent = gw7::recent_entry_author_ids(pool, topic.id, now - chrono::Duration::days(14))
                .await
                .map_err(db_err)?;
            recent.push(req.user_id);
            recips.retain(|uid| recent.contains(uid));
        }
        recips.sort_unstable();
        recips.dedup();
        Some(recips)
    } else {
        None
    };

    // `submit_homework_precheck` refuses only asset processors on a
    // non-discussion assignment: a topic's (sub)assignments submit as
    // `discussion_topic`, so the submit below can't need Rails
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
            message: Some(&cleaned_message),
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
    associations.apply(&uc_req, entry_id).await.map_err(crate::api::Fallback::after_write)?;

    if !mentioned_user_ids.is_empty() {
        gw7::insert_mentions(pool, entry_id, &mentioned_user_ids, topic.root_account_id, now)
            .await
            .map_err(db_err)?;
    }

    // Post-commit side effects: ensure MaterializedView row exists, then enqueue update job.
    gw7::ensure_materialized_view(pool, topic.id, now)
        .await
        .map_err(db_err)?;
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

    if let Some((aid, eff_due)) = first_submission_assignment {
        let course = ctx.course.as_ref().ok_or(crate::api::Fallback::AFTER_WRITE)?;
        submit_first_discussion_entry(req, submission_topic_id, course, aid, None, eff_due, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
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
    for (sub_aid, at, eff_due) in &checkpoint_submits {
        let course = ctx.course.as_ref().ok_or(crate::api::Fallback::AFTER_WRITE)?;
        submit_first_discussion_entry(req, submission_topic_id, course, *sub_aid, Some(*at), *eff_due, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let Some((sub_id, _, _, att_ids)) =
            gw7::find_active_submission_for_user(pool, *sub_aid, req.user_id).await.map_err(db_err)?
        else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        checkpoint_existing.push((sub_id, att_ids));
    }
    for (sub_id, current_att_ids) in &checkpoint_existing {
        gw7::sync_discussion_submission_attachments(pool, submission_topic_id, req.user_id, *sub_id, current_att_ids.as_deref(), now)
            .await
            .map_err(db_err)?;
        gw7::ensure_submission_attachment_associations(pool, *sub_id, topic.root_account_id, &graded_attachment_ids, now)
            .await
            .map_err(db_err)?;
    }
    if let Some((sub_id, current_att_ids)) = existing_graded_sub {
        gw7::sync_discussion_submission_attachments(
            pool,
            submission_topic_id,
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

    // `send_lti_asset_processor_notification` on the entry's save
    crate::routes::lti::notify_asset_processors_of_entry_ctx(&req.call.ctx, crate::routes::lti::AssetProcessorEntrySave {
        entry: entry_id, user: Some(req.user_id), assignment: topic.assignment_id, root_account: topic.root_account_id,
        deleted: false, current_user: Some(req.user_id),
    }).await.map_err(crate::routes::lti::after_notify)?;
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
    // `on_create_send_to_streams` runs after the topic's stream update
    if !mentioned_user_ids.is_empty() {
        if let Some(se) = gw7::stream_entry_by_id(pool, entry_id).await.map_err(db_err)? {
            let entry_yaml = build_entry_stream_item_yaml(
                &se,
                topic.title.as_deref(),
                user_ids_can_see.as_deref(),
                ctx_short_name,
                // the entry Rails just saved, in the request's zone
                StreamTimes::Fresh(&zone),
            );
            // a self-mention stays unread
            let read_states = std::collections::HashMap::new();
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

    if let Some(course_id) = module_action_course {
        for content in &module_contents {
            crate::routes::discussions::module_action::context_module_action(
                &req.call.ctx,
                course_id,
                req.user_id,
                &[*content],
                crate::routes::discussions::module_action::ModuleAction::Contributed,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
        }
    }

    // `has_a_broadcast_policy`'s `after_transaction_commit`: the mentions,
    // saved in the entry's `after_save`, registered theirs first
    if let Some(mb) = mention_broadcast {
        let mentions = gw7::entry_mention_users(pool, entry_id).await.map_err(db_err)?;
        mb.send(pool, &crate::notifications::base_url(&req.call.ctx), entry_id, &mentions, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(b) = broadcast {
        b.send(pool, &crate::notifications::base_url(&req.call.ctx), entry_id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    // `prep_page_view_for_create_discussion_entry`: an answer without errors
    // logs `log_asset_access(topic, "topics", "topics", "participate")`
    if let Some(pvt) = pv_topic {
        if pvt.id == topic.id {
            log_topic_participate(req, pvt, &ctx, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        } else {
            let pv_ctx = resolve_topic_context(pool, pvt)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            log_topic_participate(req, pvt, &pv_ctx, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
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

/// The mentioned users a new entry by the requester `grants_right?(:read)`
/// (`Mention#message`): the entry rules, for an active entry of the topic.
async fn mention_readers(
    req: &GqlRequest,
    topic: &gdisc::DiscussionTopicFullRow,
    ctx: &super::ops_discussions::ResolvedContext,
    mentioned: &[i64],
) -> Result<std::collections::HashSet<i64>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: mentioned.iter().map(|u| UserId(*u)).collect(),
        courses: ctx.course.iter().map(|c| CourseId(c.id)).collect(),
        groups: ctx.group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(ctx.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw_scope = CourseworkScope { discussion_topics: vec![topic.id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw_scope).await.map_err(db_err)?;
    // the entry isn't saved yet: rules read only its topic, author and state
    facts.coursework.discussion_entries.insert(0, PolicyEntry {
        id: 0,
        discussion_topic_id: topic.id,
        user_id: Some(UserId(req.user_id)),
        workflow_state: "active".into(),
    });
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let e = &facts.coursework.discussion_entries[&0];
            mentioned.iter().copied().filter(|u| p.grants(e, Some(UserId(*u)), "read")).collect()
        })
        .await
        .map_err(db_err)
}

/// `DiscussionTopic#ensure_particular_submission` for a student's first entry:
/// `assignment.submit_homework(user, submission_type: "discussion_topic",
/// submitted_at: <earliest active entry>)`, then the submission save jobs.
#[allow(clippy::too_many_arguments)]
async fn submit_first_discussion_entry(
    req: &GqlRequest,
    submission_topic_id: i64,
    course: &gdisc::CourseMetaRow,
    assignment_id: i64,
    submitted_at: Option<NaiveDateTime>,
    override_due_date: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let submitted_at = match submitted_at {
        Some(at) => Some(at),
        None => gw12::user_entry_stats(pool, submission_topic_id, req.user_id)
            .await
            .map_err(db_err)?
            .0,
    };
    let Some((due_at, post_manually)) = gw12::assignment_due_and_post_manually(pool, assignment_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(());
    };
    let effective_due_date = override_due_date.or(due_at);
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
        // `ensure_submission` then sets the entries' attachment ids
        attachment_ids: Some(Vec::new()),
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date,
        post_manually,
        discussion_checkpoints_enabled: checkpoints,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&req.call.ctx, sg::submit_homework(pool, assignment_id, req.user_id, &opts, now))
        .await?
        .map_err(Fallback::after_write)?;
    crate::routes::lti::notify_asset_processors_ctx(&req.call.ctx, assignment_id, res.primary_sub_id).await.map_err(crate::routes::lti::after_notify)?;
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
    submission_topic_id: i64,
    course_id: i64,
    parent_id: i64,
    top_level: bool,
    now: NaiveDateTime,
    submits: &mut Vec<(i64, NaiveDateTime, Option<NaiveDateTime>)>,
    existing: &mut Vec<(i64, Option<String>)>,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (top_min, replies, reply_min) =
        gw7::user_entry_checkpoint_stats(pool, submission_topic_id, req.user_id)
            .await
            .map_err(db_err)?;
    // this entry, created at `now`, joins the counts when writing to submission_topic_id
    let (top_min, replies, reply_min) = if submission_topic_id != topic.id {
        (top_min, replies, reply_min)
    } else if top_level {
        (top_min.or(Some(now)), replies, reply_min)
    } else {
        (top_min, replies + 1, reply_min.or(Some(now)))
    };
    for cp in gw12::ordered_checkpoints(pool, parent_id).await.map_err(db_err)? {
        let at = match cp.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => top_min,
            Some("reply_to_entry") => {
                (replies > 0 && replies >= i64::from(topic.reply_to_entry_required_count))
                    .then_some(reply_min)
                    .flatten()
            }
            _ => continue,
        };
        let Some(at) = at else { continue };
        let cp_diff = cp.only_visible_to_overrides
            || gw7::has_active_overrides_for_assignment(pool, cp.id)
                .await
                .map_err(db_err)?;
        if cp_diff
            && !canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course_id, &[req.user_id])
                .await
                .map_err(db_err)?
                .contains(&cp.id)
        {
            continue;
        }
        match gw7::find_active_submission_for_user(pool, cp.id, req.user_id).await.map_err(db_err)? {
            Some((sub_id, Some(st), ws, att_ids)) if st == "discussion_topic" && ws != "unsubmitted" => {
                existing.push((sub_id, att_ids));
            }
            _ => {
                if let Some(meta) = sg::load_assignment_submit_meta(pool, cp.id)
                    .await
                    .map_err(db_err)?
                {
                    if meta.turnitin_enabled || meta.has_tool_lookup {
                        return Err(Fallback("graphql: CreateDiscussionEntry graded topic plagiarism"));
                    }
                    let eff_due = if cp_diff {
                        gw7::submission_cached_due_date(pool, cp.id, req.user_id)
                            .await
                            .map_err(db_err)?
                            .flatten()
                    } else {
                        None
                    };
                    submits.push((cp.id, at, eff_due));
                }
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
    #[test]
    fn keyed_str_folds_as_psych() {
        // a stream item Rails wrote for an entry mentioning two users
        let msg = r#"<p>hello <span class="mceNonEditable mention" data-mention="26589">@x</span> <span class="mceNonEditable mention" data-mention="26586">@x</span> there</p>"#;
        let first = r#"<p>hello <span class="mceNonEditable mention" data-mention="26589">@x</span>"#;
        let rest = r#"<span class="mceNonEditable mention" data-mention="26586">@x</span> there</p>"#;
        assert_eq!(super::yaml_keyed_str("", "message", msg), format!("message: {first}\n  {rest}\n"));
        assert_eq!(super::yaml_keyed_str("  ", "message", msg), format!("  message: {first}\n    {rest}\n"));
        assert_eq!(super::yaml_keyed_str("  ", "lti_id", "abc"), "  lti_id: abc\n");
    }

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
