//! Wave 10 GraphQL operations owned by the graphql worker.
//!
//! 1. `CreateDiscussionTopic` (edit_v2 + educator widget dashboard variants)

use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::dashboard_rows as ddb;
use canvas_db::discussions_store as dstore;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_wave10 as gw10;
use canvas_db::graphql_w12_writes as gw12;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{
    self, CourseworkScope, DiscussionEntry as PolicyEntry, DiscussionTopic as PolicyTopic,
    TopicContext,
};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, encode_relay_id, root_field_error, opt_iso8601_utc};
use super::ops_discussions::{resolve_topic_context, view_entries};
use super::ops_wave7::{build_topic_stream_item_yaml_ext, parse_id_var, safe_entry_html};
use super::{GqlRequest, Outcome, flag_env};

const DOC_UPDATE_TOPIC_APOLLO: &str = r#"
mutation UpdateDiscussionTopic($discussionTopicId: ID!, $title: String, $message: String, $published: Boolean, $requireInitialPost: Boolean, $delayedPostAt: DateTime, $lockAt: DateTime, $allowRating: Boolean, $onlyGradersCanRate: Boolean, $onlyVisibleToOverrides: Boolean, $todoDate: DateTime, $podcastEnabled: Boolean, $podcastHasStudentPosts: Boolean, $locked: Boolean, $expanded: Boolean, $expandedLocked: Boolean, $sortOrder: DiscussionSortOrderType, $sortOrderLocked: Boolean, $discussionType: DiscussionTopicDiscussionType, $specificSections: String, $fileId: ID, $groupCategoryId: ID, $removeAttachment: Boolean, $assignment: AssignmentUpdate, $checkpoints: [DiscussionCheckpoints!], $setCheckpoints: Boolean, $ungradedDiscussionOverrides: [AssignmentOverrideCreateOrUpdate!], $anonymousState: DiscussionTopicAnonymousStateType, $notifyUsers: Boolean) {
  updateDiscussionTopic(
    input: {discussionTopicId: $discussionTopicId, title: $title, message: $message, published: $published, requireInitialPost: $requireInitialPost, delayedPostAt: $delayedPostAt, lockAt: $lockAt, discussionType: $discussionType, allowRating: $allowRating, onlyGradersCanRate: $onlyGradersCanRate, onlyVisibleToOverrides: $onlyVisibleToOverrides, todoDate: $todoDate, podcastEnabled: $podcastEnabled, podcastHasStudentPosts: $podcastHasStudentPosts, locked: $locked, expanded: $expanded, expandedLocked: $expandedLocked, sortOrder: $sortOrder, sortOrderLocked: $sortOrderLocked, specificSections: $specificSections, groupCategoryId: $groupCategoryId, fileId: $fileId, removeAttachment: $removeAttachment, assignment: $assignment, checkpoints: $checkpoints, setCheckpoints: $setCheckpoints, ungradedDiscussionOverrides: $ungradedDiscussionOverrides, anonymousState: $anonymousState, notifyUsers: $notifyUsers}
  ) {
    discussionTopic {
      _id
      contextType
      title
      message
      published
      requireInitialPost
      anonymousState
      delayedPostAt
      lockAt
      discussionType
      isAnonymousAuthor
      allowRating
      onlyGradersCanRate
      onlyVisibleToOverrides
      todoDate
      podcastEnabled
      podcastHasStudentPosts
      isAnnouncement
      replyToEntryRequiredCount
      expanded
      expandedLocked
      sortOrder
      sortOrderLocked
      attachment {
        ...EditV2Attachment
        __typename
      }
      assignment {
        _id
        name
        pointsPossible
        gradingType
        importantDates
        assignmentGroupId
        canDuplicate
        canUnpublish
        courseId
        description
        dueAt
        groupCategoryId
        id
        published
        restrictQuantitativeData
        sisId
        state
        suppressAssignment
        peerReviews {
          automaticReviews
          count
          dueAt
          enabled
          __typename
        }
        checkpoints {
          dueAt
          name
          onlyVisibleToOverrides
          pointsPossible
          tag
          __typename
        }
        __typename
      }
      __typename
    }
    errors {
      ...Error
      __typename
    }
    __typename
  }
}

fragment EditV2Attachment on File {
  id
  _id
  displayName
  url
  usageRights {
    ...EditV2UsageRights
    __typename
  }
  __typename
}

fragment EditV2UsageRights on UsageRights {
  id
  legalCopyright
  license
  useJustification
  _id
  __typename
}

fragment Error on ValidationError {
  attribute
  message
  __typename
}"#;

const DOC_CREATE_TOPIC_PLAIN: &str = r#"
mutation CreateDiscussionTopic($contextId: ID!, $contextType: DiscussionTopicContextType!, $title: String, $message: String, $published: Boolean, $requireInitialPost: Boolean, $anonymousState: DiscussionTopicAnonymousStateType, $delayedPostAt: DateTime, $lockAt: DateTime, $isAnonymousAuthor: Boolean, $allowRating: Boolean, $onlyGradersCanRate: Boolean, $onlyVisibleToOverrides: Boolean, $todoDate: DateTime, $podcastEnabled: Boolean, $podcastHasStudentPosts: Boolean, $locked: Boolean, $expanded: Boolean, $expandedLocked: Boolean, $sortOrder: DiscussionSortOrderType, $sortOrderLocked: Boolean, $discussionType: DiscussionTopicDiscussionType, $isAnnouncement: Boolean, $specificSections: String, $groupCategoryId: ID, $assignment: AssignmentCreate, $checkpoints: [DiscussionCheckpoints!], $fileId: ID, $ungradedDiscussionOverrides: [AssignmentOverrideCreateOrUpdate!]) {
  createDiscussionTopic(
    input: {contextId: $contextId, contextType: $contextType, title: $title, message: $message, published: $published, requireInitialPost: $requireInitialPost, anonymousState: $anonymousState, delayedPostAt: $delayedPostAt, lockAt: $lockAt, discussionType: $discussionType, isAnonymousAuthor: $isAnonymousAuthor, allowRating: $allowRating, onlyGradersCanRate: $onlyGradersCanRate, onlyVisibleToOverrides: $onlyVisibleToOverrides, todoDate: $todoDate, podcastEnabled: $podcastEnabled, podcastHasStudentPosts: $podcastHasStudentPosts, locked: $locked, expanded: $expanded, expandedLocked: $expandedLocked, sortOrder: $sortOrder, sortOrderLocked: $sortOrderLocked, isAnnouncement: $isAnnouncement, specificSections: $specificSections, groupCategoryId: $groupCategoryId, assignment: $assignment, checkpoints: $checkpoints, fileId: $fileId, ungradedDiscussionOverrides: $ungradedDiscussionOverrides}
  ) {
    discussionTopic {
      _id
      contextType
      title
      message
      published
      requireInitialPost
      anonymousState
      delayedPostAt
      lockAt
      discussionType
      isAnonymousAuthor
      allowRating
      onlyGradersCanRate
      onlyVisibleToOverrides
      todoDate
      podcastEnabled
      podcastHasStudentPosts
      isAnnouncement
      replyToEntryRequiredCount
      expanded
      expandedLocked
      sortOrder
      sortOrderLocked
      assignment {
        _id
        name
        pointsPossible
        gradingType
        importantDates
        assignmentGroupId
        canDuplicate
        canUnpublish
        courseId
        description
        dueAt
        groupCategoryId
        id
        published
        restrictQuantitativeData
        sisId
        state
        suppressAssignment
        peerReviews {
          automaticReviews
          count
          dueAt
          enabled
        }
        checkpoints {
          dueAt
          name
          onlyVisibleToOverrides
          pointsPossible
          tag
        }
        gradingStandard {
          _id
        }
      }
      attachment {
        ...EditV2Attachment
      }
    }
    errors {
      ...Error
    }
  }
}

fragment EditV2Attachment on File {
  id
  _id
  displayName
  url
  usageRights {
    ...EditV2UsageRights
  }
}

fragment EditV2UsageRights on UsageRights {
  id
  legalCopyright
  license
  useJustification
  _id
}

fragment Error on ValidationError {
  attribute
  message
}
"#;

const DOC_CREATE_TOPIC_APOLLO: &str = r#"
mutation CreateDiscussionTopic($contextId: ID!, $contextType: DiscussionTopicContextType!, $title: String, $message: String, $published: Boolean, $requireInitialPost: Boolean, $anonymousState: DiscussionTopicAnonymousStateType, $delayedPostAt: DateTime, $lockAt: DateTime, $isAnonymousAuthor: Boolean, $allowRating: Boolean, $onlyGradersCanRate: Boolean, $onlyVisibleToOverrides: Boolean, $todoDate: DateTime, $podcastEnabled: Boolean, $podcastHasStudentPosts: Boolean, $locked: Boolean, $expanded: Boolean, $expandedLocked: Boolean, $sortOrder: DiscussionSortOrderType, $sortOrderLocked: Boolean, $discussionType: DiscussionTopicDiscussionType, $isAnnouncement: Boolean, $specificSections: String, $groupCategoryId: ID, $assignment: AssignmentCreate, $checkpoints: [DiscussionCheckpoints!], $fileId: ID, $ungradedDiscussionOverrides: [AssignmentOverrideCreateOrUpdate!]) {
  createDiscussionTopic(
    input: {contextId: $contextId, contextType: $contextType, title: $title, message: $message, published: $published, requireInitialPost: $requireInitialPost, anonymousState: $anonymousState, delayedPostAt: $delayedPostAt, lockAt: $lockAt, discussionType: $discussionType, isAnonymousAuthor: $isAnonymousAuthor, allowRating: $allowRating, onlyGradersCanRate: $onlyGradersCanRate, onlyVisibleToOverrides: $onlyVisibleToOverrides, todoDate: $todoDate, podcastEnabled: $podcastEnabled, podcastHasStudentPosts: $podcastHasStudentPosts, locked: $locked, expanded: $expanded, expandedLocked: $expandedLocked, sortOrder: $sortOrder, sortOrderLocked: $sortOrderLocked, isAnnouncement: $isAnnouncement, specificSections: $specificSections, groupCategoryId: $groupCategoryId, assignment: $assignment, checkpoints: $checkpoints, fileId: $fileId, ungradedDiscussionOverrides: $ungradedDiscussionOverrides}
  ) {
    discussionTopic {
      _id
      contextType
      title
      message
      published
      requireInitialPost
      anonymousState
      delayedPostAt
      lockAt
      discussionType
      isAnonymousAuthor
      allowRating
      onlyGradersCanRate
      onlyVisibleToOverrides
      todoDate
      podcastEnabled
      podcastHasStudentPosts
      isAnnouncement
      replyToEntryRequiredCount
      expanded
      expandedLocked
      sortOrder
      sortOrderLocked
      assignment {
        _id
        name
        pointsPossible
        gradingType
        importantDates
        assignmentGroupId
        canDuplicate
        canUnpublish
        courseId
        description
        dueAt
        groupCategoryId
        id
        published
        restrictQuantitativeData
        sisId
        state
        suppressAssignment
        peerReviews {
          automaticReviews
          count
          dueAt
          enabled
          __typename
        }
        checkpoints {
          dueAt
          name
          onlyVisibleToOverrides
          pointsPossible
          tag
          __typename
        }
        gradingStandard {
          _id
          __typename
        }
        __typename
      }
      attachment {
        ...EditV2Attachment
        __typename
      }
      __typename
    }
    errors {
      ...Error
      __typename
    }
    __typename
  }
}

fragment EditV2Attachment on File {
  id
  _id
  displayName
  url
  usageRights {
    ...EditV2UsageRights
    __typename
  }
  __typename
}

fragment EditV2UsageRights on UsageRights {
  id
  legalCopyright
  license
  useJustification
  _id
  __typename
}

fragment Error on ValidationError {
  attribute
  message
  __typename
}
"#;

const DOC_CREATE_TOPIC_WIDGET_PLAIN: &str = r#"
mutation CreateDiscussionTopic($input: CreateDiscussionTopicInput!) {
  createDiscussionTopic(input: $input) {
    discussionTopic {
      _id
      title
    }
    errors {
      attribute
      message
    }
  }
}
"#;

const DOC_CREATE_TOPIC_WIDGET_APOLLO: &str = r#"
mutation CreateDiscussionTopic($input: CreateDiscussionTopicInput!) {
  createDiscussionTopic(input: $input) {
    discussionTopic {
      _id
      title
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_GET_EDUCATOR_COURSES_PLAIN: &str = r#"
  query GetEducatorCourses {
    allCourses {
      _id
      name
      courseCode
      sisId
      term {
        name
      }
    }
  }
"#;

const DOC_GET_EDUCATOR_COURSES_APOLLO: &str = r#"
  query GetEducatorCourses {
    allCourses {
      _id
      name
      courseCode
      sisId
      term {
        name
        __typename
      }
      __typename
    }
  }
"#;

const ENTRY_FRAGMENTS_PLAIN: &str = r#"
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
  pinnedBy { shortName }
  editor { ...DiscussionPostUser }
  author { ...DiscussionPostUser }
  attachment { ...DiscussionPostAttachment }
  entryParticipant { rating read forcedReadState reportType }
  rootEntryParticipantCounts { unreadCount repliesCount }
  lastReply { createdAt }
  permissions { ...DiscussionEntryPermissions }
  rootEntryId
  parentId
  quotedEntry {
    _id createdAt message
    author { shortName id }
    anonymousAuthor { shortName id }
    editor { shortName id }
    deleted
  }
  discussionEntryVersions { ...DiscussionEntryVersion }
  reportTypeCounts { inappropriateCount offensiveCount otherCount total }
  depth
}
fragment DiscussionPostUser on User { id _id avatarUrl displayName: shortName htmlUrl courseRoles pronouns }
fragment DiscussionPostAttachment on File { id _id displayName url }
fragment DiscussionEntryPermissions on DiscussionEntryPermissions { attach create delete rate read reply update viewRating }
fragment DiscussionEntryVersion on DiscussionEntryVersion { _id id version message updatedAt createdAt }
fragment Error on ValidationError { attribute message }
fragment AnonymousUser on AnonymousUser { id avatarUrl shortName }
"#;

const ENTRY_FRAGMENTS_APOLLO: &str = r#"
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
  pinnedBy { shortName __typename }
  editor { ...DiscussionPostUser __typename }
  author { ...DiscussionPostUser __typename }
  attachment { ...DiscussionPostAttachment __typename }
  entryParticipant { rating read forcedReadState reportType __typename }
  rootEntryParticipantCounts { unreadCount repliesCount __typename }
  lastReply { createdAt __typename }
  permissions { ...DiscussionEntryPermissions __typename }
  rootEntryId
  parentId
  quotedEntry {
    _id createdAt message
    author { shortName id __typename }
    anonymousAuthor { shortName id __typename }
    editor { shortName id __typename }
    deleted
    __typename
  }
  discussionEntryVersions { ...DiscussionEntryVersion __typename }
  reportTypeCounts { inappropriateCount offensiveCount otherCount total __typename }
  depth
  __typename
}
fragment DiscussionPostUser on User { id _id avatarUrl displayName: shortName htmlUrl courseRoles pronouns __typename }
fragment DiscussionPostAttachment on File { id _id displayName url __typename }
fragment DiscussionEntryPermissions on DiscussionEntryPermissions { attach create delete rate read reply update viewRating __typename }
fragment DiscussionEntryVersion on DiscussionEntryVersion { _id id version message updatedAt createdAt __typename }
fragment Error on ValidationError { attribute message __typename }
fragment AnonymousUser on AnonymousUser { id avatarUrl shortName __typename }
"#;

const DOC_UPDATE_ENTRY_HEAD_PLAIN: &str = r#"
mutation UpdateDiscussionEntry($discussionEntryId: ID!, $message: String, $fileId: ID, $removeAttachment: Boolean, $quotedEntryId: ID, $pinType: DiscussionEntryPinningType) {
  updateDiscussionEntry(input: {discussionEntryId: $discussionEntryId, message: $message, fileId: $fileId, removeAttachment: $removeAttachment, quotedEntryId: $quotedEntryId, pinType: $pinType}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser } }
    errors { ...Error }
  }
}
"#;

const DOC_UPDATE_ENTRY_HEAD_APOLLO: &str = r#"
mutation UpdateDiscussionEntry($discussionEntryId: ID!, $message: String, $fileId: ID, $removeAttachment: Boolean, $quotedEntryId: ID, $pinType: DiscussionEntryPinningType) {
  updateDiscussionEntry(input: {discussionEntryId: $discussionEntryId, message: $message, fileId: $fileId, removeAttachment: $removeAttachment, quotedEntryId: $quotedEntryId, pinType: $pinType}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser __typename } __typename }
    errors { ...Error __typename }
    __typename
  }
}
"#;

const DOC_DELETE_ENTRY_HEAD_PLAIN: &str = r#"
mutation DeleteDiscussionEntry($id: ID!) {
  deleteDiscussionEntry(input: {id: $id}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser } }
    errors { ...Error }
  }
}
"#;

const DOC_DELETE_ENTRY_HEAD_APOLLO: &str = r#"
mutation DeleteDiscussionEntry($id: ID!) {
  deleteDiscussionEntry(input: {id: $id}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser __typename } __typename }
    errors { ...Error __typename }
    __typename
  }
}
"#;

const RESTORE_ENTRY_FRAGMENTS_PLAIN: &str = r#"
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
  pinnedBy { shortName }
  editor { ...DiscussionPostUser }
  author { ...DiscussionPostUser }
  attachment { ...DiscussionPostAttachment }
  entryParticipant { rating read forcedReadState reportType }
  rootEntryParticipantCounts { unreadCount repliesCount }
  lastReply { createdAt }
  permissions { ...DiscussionEntryPermissions }
  rootEntryId
  parentId
  quotedEntry {
    _id createdAt message
    author { shortName id }
    anonymousAuthor { shortName id }
    editor { shortName id }
    deleted
  }
  discussionEntryVersions { ...DiscussionEntryVersion }
  reportTypeCounts { inappropriateCount offensiveCount otherCount total }
  depth
}
fragment DiscussionPostUser on User { id _id avatarUrl displayName: shortName htmlUrl courseRoles pronouns }
fragment DiscussionPostAttachment on File { id _id displayName url }
fragment DiscussionEntryPermissions on DiscussionEntryPermissions { attach create delete rate read reply update viewRating }
fragment DiscussionEntryVersion on DiscussionEntryVersion { _id id version message updatedAt createdAt }
fragment AnonymousUser on AnonymousUser { id avatarUrl shortName }
fragment Error on ValidationError { attribute message }
"#;

const RESTORE_ENTRY_FRAGMENTS_APOLLO: &str = r#"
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
  pinnedBy { shortName __typename }
  editor { ...DiscussionPostUser __typename }
  author { ...DiscussionPostUser __typename }
  attachment { ...DiscussionPostAttachment __typename }
  entryParticipant { rating read forcedReadState reportType __typename }
  rootEntryParticipantCounts { unreadCount repliesCount __typename }
  lastReply { createdAt __typename }
  permissions { ...DiscussionEntryPermissions __typename }
  rootEntryId
  parentId
  quotedEntry {
    _id createdAt message
    author { shortName id __typename }
    anonymousAuthor { shortName id __typename }
    editor { shortName id __typename }
    deleted
    __typename
  }
  discussionEntryVersions { ...DiscussionEntryVersion __typename }
  reportTypeCounts { inappropriateCount offensiveCount otherCount total __typename }
  depth
  __typename
}
fragment DiscussionPostUser on User { id _id avatarUrl displayName: shortName htmlUrl courseRoles pronouns __typename }
fragment DiscussionPostAttachment on File { id _id displayName url __typename }
fragment DiscussionEntryPermissions on DiscussionEntryPermissions { attach create delete rate read reply update viewRating __typename }
fragment DiscussionEntryVersion on DiscussionEntryVersion { _id id version message updatedAt createdAt __typename }
fragment AnonymousUser on AnonymousUser { id avatarUrl shortName __typename }
fragment Error on ValidationError { attribute message __typename }
"#;

const DOC_RESTORE_ENTRY_HEAD_PLAIN: &str = r#"
mutation RestoreDeletedDiscussionEntry($discussionEntryId: ID!) {
  restoreDeletedDiscussionEntry(input: {discussionEntryId: $discussionEntryId}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser } }
    errors { ...Error }
  }
}
"#;

const DOC_RESTORE_ENTRY_HEAD_APOLLO: &str = r#"
mutation RestoreDeletedDiscussionEntry($discussionEntryId: ID!) {
  restoreDeletedDiscussionEntry(input: {discussionEntryId: $discussionEntryId}) {
    discussionEntry { ...DiscussionEntry anonymousAuthor { ...AnonymousUser __typename } __typename }
    errors { ...Error __typename }
    __typename
  }
}
"#;

struct Hashes {
    create_topic_plain: String,
    create_topic_apollo: String,
    create_topic_widget_plain: String,
    create_topic_widget_apollo: String,
    educator_courses_plain: String,
    educator_courses_apollo: String,
    update_entry_plain: String,
    update_entry_apollo: String,
    delete_entry_plain: String,
    delete_entry_apollo: String,
    restore_entry_plain: String,
    restore_entry_apollo: String,
}

fn update_topic_hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| doc_hash(DOC_UPDATE_TOPIC_APOLLO))
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes(); update_topic_hash();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| {
        let ep = ENTRY_FRAGMENTS_PLAIN;
        let ea = ENTRY_FRAGMENTS_APOLLO;
        Hashes {
            create_topic_plain: doc_hash(DOC_CREATE_TOPIC_PLAIN),
            create_topic_apollo: doc_hash(DOC_CREATE_TOPIC_APOLLO),
            create_topic_widget_plain: doc_hash(DOC_CREATE_TOPIC_WIDGET_PLAIN),
            create_topic_widget_apollo: doc_hash(DOC_CREATE_TOPIC_WIDGET_APOLLO),
            educator_courses_plain: doc_hash(DOC_GET_EDUCATOR_COURSES_PLAIN),
            educator_courses_apollo: doc_hash(DOC_GET_EDUCATOR_COURSES_APOLLO),
            update_entry_plain: doc_hash(&format!("{DOC_UPDATE_ENTRY_HEAD_PLAIN}\n{ep}")),
            update_entry_apollo: doc_hash(&format!("{DOC_UPDATE_ENTRY_HEAD_APOLLO}\n{ea}")),
            delete_entry_plain: doc_hash(&format!("{DOC_DELETE_ENTRY_HEAD_PLAIN}\n{ep}")),
            delete_entry_apollo: doc_hash(&format!("{DOC_DELETE_ENTRY_HEAD_APOLLO}\n{ea}")),
            restore_entry_plain: doc_hash(&format!(
                "{DOC_RESTORE_ENTRY_HEAD_PLAIN}\n{RESTORE_ENTRY_FRAGMENTS_PLAIN}"
            )),
            restore_entry_apollo: doc_hash(&format!(
                "{DOC_RESTORE_ENTRY_HEAD_APOLLO}\n{RESTORE_ENTRY_FRAGMENTS_APOLLO}"
            )),
        }
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "UpdateDiscussionTopic" if dh == update_topic_hash() => Some(update_discussion_topic(req).await),
        "CreateDiscussionTopic" => {
            if dh == h.create_topic_plain {
                Some(create_discussion_topic(req, false, false).await)
            } else if dh == h.create_topic_apollo {
                Some(create_discussion_topic(req, true, false).await)
            } else if dh == h.create_topic_widget_plain {
                Some(create_discussion_topic(req, false, true).await)
            } else if dh == h.create_topic_widget_apollo {
                Some(create_discussion_topic(req, true, true).await)
            } else {
                None
            }
        }
        "GetEducatorCourses" => {
            if dh == h.educator_courses_plain {
                Some(get_educator_courses(req, false).await)
            } else if dh == h.educator_courses_apollo {
                Some(get_educator_courses(req, true).await)
            } else {
                None
            }
        }
        "UpdateDiscussionEntry" => {
            if dh == h.update_entry_plain {
                Some(update_discussion_entry_op(req, false).await)
            } else if dh == h.update_entry_apollo {
                Some(update_discussion_entry_op(req, true).await)
            } else {
                None
            }
        }
        "DeleteDiscussionEntry" => {
            if dh == h.delete_entry_plain {
                Some(delete_discussion_entry_op(req, false).await)
            } else if dh == h.delete_entry_apollo {
                Some(delete_discussion_entry_op(req, true).await)
            } else {
                None
            }
        }
        "RestoreDeletedDiscussionEntry" => {
            if dh == h.restore_entry_plain {
                Some(restore_deleted_discussion_entry_op(req, false).await)
            } else if dh == h.restore_entry_apollo {
                Some(restore_deleted_discussion_entry_op(req, true).await)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    super::raised::db_err(e)
}

fn typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

fn opt_bool_map(vars: &Map<String, Value>, key: &str) -> Result<Option<bool>, Fallback> {
    match vars.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(Fallback("graphql: CreateDiscussionTopic non-boolean var")),
    }
}

fn opt_str_map<'a>(vars: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, Fallback> {
    match vars.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(Fallback("graphql: CreateDiscussionTopic non-string var")),
    }
}

fn opt_dt_map(
    vars: &Map<String, Value>,
    key: &str,
) -> Result<Option<NaiveDateTime>, Fallback> {
    match vars.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            chrono::DateTime::parse_from_rfc3339(trimmed)
                .map(|dt| Some(dt.naive_utc()))
                .map_err(|_| Fallback("graphql: CreateDiscussionTopic non-rfc3339 date"))
        }
        Some(_) => Err(Fallback("graphql: CreateDiscussionTopic invalid date var")),
    }
}

fn is_utc_tz(tz: Option<&str>) -> bool {
    match tz {
        None => true,
        Some(s) => {
            let t = s.trim();
            t.is_empty()
                || t.eq_ignore_ascii_case("utc")
                || t.eq_ignore_ascii_case("etc/utc")
                || t == "GMT"
        }
    }
}

fn create_topic_validation_error(req: &GqlRequest, apollo: bool, msg: &str) -> Outcome {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String("message".into()));
    err.insert("message".into(), Value::String(msg.into()));
    typename(&mut err, apollo, "ValidationError");
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    typename(&mut payload, apollo, "CreateDiscussionTopicPayload");
    let mut data = Map::new();
    data.insert("createDiscussionTopic".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn update_user_ann_lock_pref(
    req: &GqlRequest,
    unlocked: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: CreateDiscussionTopic user not found"))?;
    let mut pairs: Vec<(YVal, YVal)> = match row.preferences.as_deref() {
        Some(s) if !s.trim().is_empty() => match yaml::decode(s) {
            Ok(YVal::Hash(h)) => h,
            _ => return Err(Fallback("graphql: CreateDiscussionTopic prefs yaml")),
        },
        _ => Vec::new(),
    };
    let key = "create_announcements_unlocked";
    if pairs.iter().any(|(k, _)| matches!(k, YVal::Str(s) if s == key)) {
        return Err(Fallback("graphql: CreateDiscussionTopic string pref key"));
    }
    let new_val = YVal::Bool(unlocked);
    match pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) if s == key))
    {
        Some(i) => pairs[i].1 = new_val,
        None => pairs.push((YVal::Symbol(key.into()), new_val)),
    }
    let dumped = yaml::encode(&YVal::Hash(pairs));
    ddb::update_user_preferences(pool, req.user_id, &dumped, now)
        .await
        .map_err(db_err)?;
    Ok(())
}

async fn enqueue_delayed_post_job(
    pool: &canvas_db::PgPool,
    is_announcement: bool,
    topic_id: i64,
    run_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        // the record's own class (`Announcement` is an STI subclass)
        canvas_jobs::ruby::PerformableMethod::on_record(
            if is_announcement { "Announcement" } else { "DiscussionTopic" },
            topic_id,
            "update_based_on_date",
        )
        .kwargs(vec![(
            "for_blueprint".into(),
            canvas_jobs::ruby::RubyValue::Nil,
        )])
        // `delay(...)` from the topic's own after_save callback.
        .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        run_at: Some(run_at),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(db_err)?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

async fn create_discussion_topic(req: &GqlRequest, apollo: bool, widget: bool) -> Outcome {
    let vars: &Map<String, Value> = if widget {
        match req.variables.get("input") {
            Some(Value::Object(m)) => m,
            _ => return Err(Fallback("graphql: CreateDiscussionTopic missing input")),
        }
    } else {
        &req.variables
    };

    // Unsupported complex features fall back cleanly before any write.
    // A graded topic runs `CreateAssignment` with the topic as its submittable.
    let graded_input = match vars.get("assignment") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) if !m.is_empty() => Some(m),
        Some(_) => return Err(Fallback("graphql: CreateDiscussionTopic assignment")),
    };
    // checkpoints: two "everyone"-dated checkpoints on a new graded topic
    let create_checkpoints = match vars.get("checkpoints") {
        Some(Value::Array(a)) if !a.is_empty() => {
            if graded_input.is_none_or(|g| g.get("forCheckpoints") != Some(&Value::Bool(true))) {
                return Err(Fallback("graphql: CreateDiscussionTopic checkpoints"));
            }
            Some(super::ops_w12_writes::parse_checkpoints(vars.get("checkpoints").unwrap_or(&Value::Null))?)
        }
        Some(Value::Array(_)) | None | Some(Value::Null) => None,
        Some(_) => return Err(Fallback("graphql: CreateDiscussionTopic checkpoints")),
    };
    if create_checkpoints.is_none() && graded_input.is_some_and(|g| g.get("forCheckpoints") == Some(&Value::Bool(true))) {
        return Err(Fallback("graphql: CreateDiscussionTopic checkpoints"));
    }
    // a group discussion: `refresh_subtopics` makes one child topic per group
    let group_category_id: Option<i64> = match vars.get("groupCategoryId") {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            // `validate_and_remove_group_category_id`'s mismatch error
            if graded_input.is_some_and(|g| g.get("groupCategoryId").is_some_and(|v| !v.is_null())) {
                return Err(Fallback("graphql: CreateDiscussionTopic assignment groupCategoryId"));
            }
            Some(s.trim().parse().map_err(|_| Fallback("graphql: CreateDiscussionTopic groupCategoryId"))?)
        }
        Some(Value::String(_)) | None | Some(Value::Null) => None,
        Some(_) => return Err(Fallback("graphql: CreateDiscussionTopic groupCategoryId")),
    };
    let create_overrides: Option<Vec<Value>> = match vars.get("ungradedDiscussionOverrides") {
        Some(Value::Array(a)) if !a.is_empty() => {
            if graded_input.is_some() {
                return Err(Fallback("graphql: CreateDiscussionTopic overrides"));
            }
            Some(a.clone())
        }
        Some(Value::Array(_)) | None | Some(Value::Null) => None,
        Some(_) => return Err(Fallback("graphql: CreateDiscussionTopic overrides")),
    };

    let Some(context_id) = parse_id_var(
        vars.get("contextId"),
        "Context",
        "graphql: CreateDiscussionTopic invalid contextId",
    )? else {
        return Err(Fallback("graphql: CreateDiscussionTopic missing contextId"));
    };
    let Some(context_type) = opt_str_map(vars, "contextType")? else {
        return Err(Fallback("graphql: CreateDiscussionTopic missing contextType"));
    };
    if !matches!(context_type, "Course" | "Group") {
        return Err(Fallback("graphql: CreateDiscussionTopic invalid contextType"));
    }

    let is_announcement = opt_bool_map(vars, "isAnnouncement")?.unwrap_or(false);
    let published = opt_bool_map(vars, "published")?.unwrap_or(false);
    let require_initial_post = opt_bool_map(vars, "requireInitialPost")?.unwrap_or(false);
    let allow_rating = opt_bool_map(vars, "allowRating")?.unwrap_or(false);
    let only_graders_can_rate = opt_bool_map(vars, "onlyGradersCanRate")?.unwrap_or(false);
    let only_visible_to_overrides = opt_bool_map(vars, "onlyVisibleToOverrides")?.unwrap_or(false);
    let podcast_enabled = opt_bool_map(vars, "podcastEnabled")?.unwrap_or(false);
    let podcast_has_student_posts = opt_bool_map(vars, "podcastHasStudentPosts")?.unwrap_or(false);
    let input_locked = opt_bool_map(vars, "locked")?;
    let has_expanded = vars.contains_key("expanded");
    let has_expanded_locked = vars.contains_key("expandedLocked");
    let expanded = opt_bool_map(vars, "expanded")?.unwrap_or(false);
    let expanded_locked = opt_bool_map(vars, "expandedLocked")?.unwrap_or(false);
    let sort_order_locked = opt_bool_map(vars, "sortOrderLocked")?.unwrap_or(false);
    let is_anonymous_author_in = opt_bool_map(vars, "isAnonymousAuthor")?.unwrap_or(false);

    let raw_anon = opt_str_map(vars, "anonymousState")?;
    let anonymous_state: Option<&str> = match raw_anon {
        Some(s @ ("partial_anonymity" | "full_anonymity")) => Some(s),
        _ => None,
    };

    let discussion_type = match opt_str_map(vars, "discussionType")? {
        None => "threaded",
        Some(s @ ("not_threaded" | "threaded" | "flat" | "side_comment")) => s,
        Some(_) => return Err(Fallback("graphql: CreateDiscussionTopic discussionType")),
    };
    let sort_order = match opt_str_map(vars, "sortOrder")? {
        Some(s @ ("asc" | "desc" | "inherit")) => s,
        _ => "desc",
    };

    let delayed_post_at = opt_dt_map(vars, "delayedPostAt")?;
    let lock_at = opt_dt_map(vars, "lockAt")?;
    let todo_date = opt_dt_map(vars, "todoDate")?;

    let file_id = parse_id_var(
        vars.get("fileId"),
        "Attachment",
        "graphql: CreateDiscussionTopic invalid fileId",
    )?;
    let raw_title = opt_str_map(vars, "title")?;
    if raw_title.is_some_and(|t| t.chars().count() > 255) {
        return Err(Fallback("graphql: CreateDiscussionTopic title too long"));
    }
    let stored_title = match raw_title {
        Some(t) if !t.trim().is_empty() => t,
        _ => "No Title",
    };
    let raw_message = opt_str_map(vars, "message")?;
    let specific_sections = opt_str_map(vars, "specificSections")?;

    let pool = req.call.ctx.app.db.default_pool();
    let (course_meta, group_ctx, root_account_id) = if context_type == "Course" {
        let Some(c) = gdisc::find_course_meta(pool, context_id)
            .await
            .map_err(db_err)?
        else {
            return Err(Fallback("graphql: CreateDiscussionTopic course not found"));
        };
        let raid = c.root_account_id;
        (Some(c), None, raid)
    } else {
        let Some(g) = gdisc::find_group_context(pool, context_id)
            .await
            .map_err(db_err)?
        else {
            return Err(Fallback("graphql: CreateDiscussionTopic group not found"));
        };
        let parent_c = if g.context_type == "Course" {
            gdisc::find_course_meta(pool, g.context_id)
                .await
                .map_err(db_err)?
        } else {
            None
        };
        let raid = g.root_account_id;
        (parent_c, Some(g), raid)
    };

    // `Time.zone` formats the lock explanation; `lock_at=` applies
    // `fancy_midnight` in `context.time_zone`
    let zone = crate::time_parse::request_zone(&req.call.ctx).await?;
    if let Some(lock) = lock_at {
        let context_zone = match &course_meta {
            Some(c) => match c.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
                Some(z) => z,
                None => crate::time_parse::account_zone(
                    gdisc::root_account_default_time_zone(pool, root_account_id).await.map_err(db_err)?.as_deref(),
                ),
            },
            None => return Err(Fallback("graphql: CreateDiscussionTopic account group lock_at")),
        };
        let local = context_zone.utc_to_local(lock);
        if local.hour() == 0 && local.minute() == 0 && local.second() == 0 {
            return Err(Fallback("graphql: CreateDiscussionTopic fancy_midnight lock_at"));
        }
    }
    if create_checkpoints.is_some() && !zone.is_utc() {
        return Err(Fallback("graphql: CreateDiscussionTopic checkpoints in a non-UTC Time.zone"));
    }
    if (graded_input.is_some() || file_id.is_some()) && !zone.is_utc() {
        // their payloads format times in UTC
        return Err(Fallback("graphql: CreateDiscussionTopic assignment or file in a non-UTC Time.zone"));
    }

    // Load policy facts.
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: course_meta.iter().map(|c| CourseId(c.id)).collect(),
        groups: group_ctx.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    coursework_facts::load(pool, &mut facts, &CourseworkScope::default())
        .await
        .map_err(super::raised::db_err)?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let initial_ws = if published || is_announcement {
        "active"
    } else {
        "unpublished"
    };
    let topic_ctx = if context_type == "Course" {
        TopicContext::Course(CourseId(context_id))
    } else {
        TopicContext::Group(context_id)
    };

    let (
        can_manage_ctx,
        can_manage_content_add,
        allow_student_anon,
        lock_all_announcements,
        can_create,
        can_attach,
        can_read_as_admin,
        course_files_admin,
        group_files_admin,
        disable_uuid_verifier,
        has_read_roster,
        has_roster_admin,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = Some(UserId(req.user_id));
            let draft = PolicyTopic {
                id: 0,
                context: topic_ctx,
                is_announcement,
                user_id: uid,
                workflow_state: initial_ws.to_string(),
                delayed_post_at,
                unlock_at: delayed_post_at,
                lock_at,
                locked: input_locked.unwrap_or(false),
                could_be_locked: false,
                assignment_id: None,
                root_topic_id: None,
                group_category_id: None,
                allow_rating,
                only_graders_can_rate,
                is_section_specific: false,
                only_visible_to_overrides,
                // only `reply` reads these, and nothing asks it of a draft
                threaded_or_has_replies: false,
                has_checkpoints: false,
            };
            let (cm, cmca, asa, laa, hrr, hra) = match topic_ctx {
                TopicContext::Course(cid) => {
                    let cf = &facts.courses[&cid];
                    (
                        p.grants(cf, uid, "manage"),
                        p.grants(cf, uid, "manage_course_content_add"),
                        cf.settings.truthy("allow_student_anonymous_discussion_topics"),
                        cf.settings.truthy("lock_all_announcements"),
                        p.grants(cf, uid, "read_roster"),
                        p.grants(cf, uid, "read_as_admin")
                            || p.grants(cf, uid, "view_all_grades")
                            || p.grants(cf, uid, "manage_grades")
                            || p.grants(cf, uid, "manage_students")
                            || p.grants(cf, uid, "allow_course_admin_actions"),
                    )
                }
                TopicContext::Group(gid) => {
                    let gf = facts.group_facts.groups.get(&gid);
                    (
                        gf.is_some_and(|g| p.grants(g, uid, "manage")),
                        gf.is_some_and(|g| p.grants(g, uid, "manage_course_content_add")),
                        false,
                        false,
                        false,
                        false,
                    )
                }
                TopicContext::Other => (false, false, false, false, false, false),
            };
            let c_fadmin = course_meta.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, uid, "read_as_admin") || p.grants(cf, uid, "manage_files_add")
            });
            let g_fadmin = group_ctx.as_ref().is_some_and(|g| {
                facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                    p.grants(gf, uid, "read_as_admin") || p.grants(gf, uid, "manage_files_add")
                })
            });
            let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
            let dis_ver = p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
            (
                cm,
                cmca,
                asa,
                laa,
                p.grants(&draft, uid, "create"),
                p.grants(&draft, uid, "attach"),
                p.grants(&draft, uid, "read_as_admin"),
                c_fadmin,
                g_fadmin,
                dis_ver,
                hrr,
                hra,
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    // Check site_admin a11y_checker_additional_resources flag (rare, triggers scan job).
    if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        if env
            .feature_enabled(&sa_target, "a11y_checker_additional_resources")
            .await
            .unwrap_or(false)
        {
            return Err(Fallback("graphql: CreateDiscussionTopic a11y scan"));
        }
    }

    // 1. Pre-authorization validations (exact order from CreateDiscussionTopic#resolve).
    if anonymous_state.is_some()
        && context_type == "Course"
        && !allow_student_anon
        && !can_manage_ctx
    {
        return create_topic_validation_error(
            req,
            apollo,
            "You are not able to create an anonymous discussion",
        );
    }
    if anonymous_state.is_some() && context_type == "Group" {
        return create_topic_validation_error(
            req,
            apollo,
            "You are not able to create a group anonymous discussion",
        );
    }
    if todo_date.is_some() && !can_manage_content_add {
        return create_topic_validation_error(
            req,
            apollo,
            "You do not have permission to add this topic to the student to-do list.",
        );
    }

    // 2. Authorization check (`verify_authorized_action!(discussion_topic, :create)`).
    if !can_create {
        // `verify_authorized_action!` raises before anything is saved.
        return root_field_error(req, "createDiscussionTopic", "not found");
    }

    // 3. Announcement specific_sections handling.
    let (is_section_specific, section_ids): (bool, Vec<i64>) = if is_announcement {
        if let Some(spec) = specific_sections.filter(|s| !s.is_empty() && *s != "all") {
            if context_type != "Course" {
                return Err(Fallback(
                    "graphql: CreateDiscussionTopic group specific_sections",
                ));
            }
            let mut sids = Vec::new();
            for part in spec.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let Ok(id) = p.parse::<i64>() else {
                    return Err(Fallback("graphql: CreateDiscussionTopic bad section id"));
                };
                sids.push(id);
            }
            sids.sort_unstable();
            sids.dedup();
            if sids.is_empty() {
                return Err(Fallback("graphql: CreateDiscussionTopic empty sections"));
            }
            let found = gw10::existing_course_section_ids(pool, &sids)
                .await
                .map_err(db_err)?;
            if found.len() != sids.len() {
                return Err(Fallback("graphql: CreateDiscussionTopic section not found"));
            }
            // verify_specific_section_visibilities
            let active_sids = gw10::active_course_section_ids_in(pool, context_id, &sids)
                .await
                .map_err(db_err)?;
            let user_enrs = gw10::user_course_enrollment_sections(pool, context_id, req.user_id)
                .await
                .map_err(db_err)?;
            if user_enrs.iter().any(|(_, _, _, is_temp)| *is_temp) {
                return Err(Fallback("graphql: CreateDiscussionTopic temp enrollment"));
            }
            let limited_to_sec = !user_enrs.is_empty()
                && user_enrs.iter().all(|(_, lim, _, _)| *lim);
            let all_student_obs = !user_enrs.is_empty()
                && user_enrs.iter().all(|(_, _, ty, _)| {
                    matches!(
                        ty.as_str(),
                        "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
                    )
                });
            let restricted = !(has_read_roster || has_roster_admin);
            let invalid: Vec<i64> = if restricted || limited_to_sec || all_student_obs {
                let vis: Vec<i64> = user_enrs.iter().map(|(sid, _, _, _)| *sid).collect();
                active_sids
                    .into_iter()
                    .filter(|sid| !vis.contains(sid))
                    .collect()
            } else {
                Vec::new()
            };
            if !invalid.is_empty() {
                let joined = invalid
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                return create_topic_validation_error(
                    req,
                    apollo,
                    &format!(
                        "You do not have permissions to modify discussion for section(s) {joined}"
                    ),
                );
            }
            (true, sids)
        } else {
            (false, Vec::new())
        }
    } else {
        (false, Vec::new())
    };

    // 4. Expanded lock validation (`create_discussion_topic.rb:124-126`).
    if has_expanded && has_expanded_locked && !expanded && expanded_locked {
        return create_topic_validation_error(
            req,
            apollo,
            "Cannot set default thread state locked, when threads are collapsed",
        );
    }
    if expanded_locked && !expanded {
        return Err(Fallback("graphql: CreateDiscussionTopic collapsed locked"));
    }

    // 5. Message presence + safe HTML check.
    let req_host = req
        .call
        .origin
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let stored_message: Option<&str> = match raw_message {
        Some(m) if !m.trim().is_empty() => {
            if !safe_entry_html(m, req_host) {
                return Err(Fallback("graphql: CreateDiscussionTopic html sanitize"));
            }
            Some(m)
        }
        _ => None,
    };
    if is_announcement && stored_message.is_none() {
        return Err(Fallback("graphql: CreateDiscussionTopic blank announcement"));
    }

    // 6. Attachment ownership + attach permission check.
    if let Some(fid) = file_id {
        let Some(owner_id) = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)? else {
            return Err(Fallback("graphql: CreateDiscussionTopic attachment not found"));
        };
        if owner_id != Some(req.user_id) {
            return Err(Fallback(
                "graphql: CreateDiscussionTopic attachment wrong owner",
            ));
        }
        if !can_attach {
            return create_topic_validation_error(req, apollo, "Insufficient attach permissions");
        }
    }

    // 7. Compute final workflow_state and locked.
    let should_not_post_yet = delayed_post_at.is_some_and(|d| d > now);
    let should_lock_yet = lock_at.is_some_and(|d| d < now);
    let final_ws = if should_not_post_yet && initial_ws == "active" {
        "post_delayed"
    } else {
        initial_ws
    };
    let mut final_locked = input_locked.unwrap_or(false);
    if is_announcement && !final_locked && context_type == "Course" && lock_all_announcements {
        final_locked = true;
    }

    // `DiscussionType#message` for a non-admin: a topic posting later is locked
    // until then (`lock_explanation`); a past lock date still lets them view it.
    let lock_message = match delayed_post_at {
        Some(d) if !can_read_as_admin && should_not_post_yet => Some(format!(
            "This topic is locked until {}.",
            canvas_serializers::locked_for::datetime_string_event(zone.utc_to_local(d), zone.utc_to_local(now))
        )),
        _ => None,
    };

    // 8. Broadcast & observer-alert side-effect guards BEFORE writing.
    // `Announcement`'s policy replaces `DiscussionTopic`'s: a published course
    // announcement that's available now sends both of its notifications.
    let ann_broadcast = if is_announcement
        && context_type == "Course"
        && !should_not_post_yet
        && final_ws == "active"
    {
        if should_lock_yet {
            if gw7::has_any_notification(pool, &["New Announcement", "Announcement Created By You"])
                .await
                .map_err(db_err)?
            {
                return Err(Fallback("graphql: CreateDiscussionTopic broadcast notification"));
            }
            None
        } else {
            crate::notifications::plan_announcement(
                pool,
                &crate::notifications::AnnouncementFacts {
                    course_id: context_id,
                    root_account_id,
                    author: Some(req.user_id),
                    locked: final_locked,
                    section_specific: is_section_specific,
                    message: stored_message,
                },
            )
            .await?
        }
    } else if is_announcement && context_type == "Course" {
        // a post_delayed (or unpublished) announcement isn't new yet: no broadcast
        None
    } else {
        let names: &[&str] = if is_announcement {
            &["New Announcement", "Announcement Created By You"]
        } else {
            &["New Discussion Topic", "New Announcement", "Announcement Created By You"]
        };
        if gw7::has_any_notification(pool, names).await.map_err(db_err)? {
            return Err(Fallback("graphql: CreateDiscussionTopic broadcast notification"));
        }
        None
    };
    if is_announcement
        && context_type == "Course"
        && final_ws == "active"
        && gw10::course_has_active_assigned_observers(pool, context_id)
            .await
            .map_err(db_err)?
    {
        return Err(Fallback("graphql: CreateDiscussionTopic observer alerts"));
    }

    // 9. Compute stream & announcement participant recipients BEFORE writing.
    let effective_published = is_announcement || final_ws != "unpublished";
    let should_send_to_stream = effective_published && !should_not_post_yet;
    let mut stream_recips: Vec<i64> = Vec::new();
    let mut ann_part_ids: Vec<i64> = Vec::new();
    if should_send_to_stream {
        if context_type == "Course" {
            let c = course_meta.as_ref().unwrap();
            if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                return Err(Fallback("graphql: CreateDiscussionTopic inactive course stream"));
            }
            // `not_available_anymore?`: only admins get the stream item
            let base = if should_lock_yet {
                if is_announcement {
                    return Err(Fallback("graphql: CreateDiscussionTopic locked announcement stream"));
                }
                gw12::active_course_admin_ids(pool, c.id, now).await.map_err(db_err)?
            } else {
                gw7::active_course_participant_ids(pool, c.id, now).await.map_err(db_err)?
            };
            let visible = if is_section_specific {
                gw10::filter_users_with_section_visibility(pool, c.id, &section_ids, &base)
                    .await
                    .map_err(db_err)?
            } else {
                base
            };
            if is_announcement {
                ann_part_ids = visible.clone();
            }
            stream_recips = visible;
        } else {
            let g = group_ctx.as_ref().unwrap();
            if g.workflow_state != "available" || should_lock_yet {
                return Err(Fallback("graphql: CreateDiscussionTopic inactive group stream"));
            }
            if let Some(c) = &course_meta {
                if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                    return Err(Fallback("graphql: CreateDiscussionTopic inactive course stream"));
                }
            }
            stream_recips = gw7::active_group_participant_ids(
                pool,
                g.id,
                course_meta.as_ref().map(|c| c.id),
                now,
            )
            .await
            .map_err(db_err)?;
        }
        // `participants` adds the author; `participating_admins` (locked) doesn't
        if !should_lock_yet && !stream_recips.contains(&req.user_id) {
            stream_recips.push(req.user_id);
        }
        stream_recips.sort_unstable();
        stream_recips.dedup();
    }

    // Check attachment serialization preconditions BEFORE writing.
    let att_row = if let Some(fid) = file_id {
        let atts = gdisc::attachments_by_ids(pool, &[fid])
            .await
            .map_err(db_err)?;
        let Some(att) = atts.get(&fid).cloned() else {
            return Err(Fallback("graphql: CreateDiscussionTopic att load"));
        };
        Some(att)
    } else {
        None
    };

    let sub_groups = match group_category_id {
        Some(gc) => {
            if context_type != "Course" || is_announcement {
                return Err(Fallback(
                    "graphql: CreateDiscussionTopic groupCategoryId context",
                ));
            }
            Some(
                gw12::course_category_groups(pool, context_id, gc)
                    .await
                    .map_err(db_err)?
                    .ok_or(Fallback("graphql: CreateDiscussionTopic groupCategoryId"))?,
            )
        }
        None => None,
    };
    // `update_ungraded_discussion` after the save: checked now (before the
    // graded create writes), applied below
    if let Some(list) = &create_overrides {
        if context_type != "Course" || is_announcement {
            return Err(Fallback("graphql: CreateDiscussionTopic overrides context"));
        }
        super::ops_w12_writes::check_create_ungraded_overrides(
            req,
            context_id,
            list,
            delayed_post_at,
            lock_at,
        )
        .await?;
    }

    // Graded: `CreateAssignment` before the topic's writes; the topic takes the
    // assignment's `lock_at` / `unlock_at`.
    let graded = match graded_input {
        Some(input) => {
            if context_type != "Course" || is_announcement {
                return Err(Fallback("graphql: CreateDiscussionTopic assignment context"));
            }
            let for_checkpoints = create_checkpoints.is_some();
            // `update_assignment` would re-save a parent whose visibility differs
            if let Some(list) = &create_checkpoints {
                let parent_only_visible = input.get("onlyVisibleToOverrides") == Some(&Value::Bool(true));
                if list.iter().any(|c| c.only_visible != parent_only_visible) {
                    return Err(Fallback("graphql: CreateDiscussionTopic checkpoint visibility"));
                }
            }
            if for_checkpoints {
                if input.get("postToSis") == Some(&Value::Bool(true))
                    || gw12::course_restricts_quantitative_data(pool, context_id).await.map_err(db_err)?
                {
                    return Err(Fallback("graphql: CreateDiscussionTopic checkpoints validation"));
                }
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, context_id).await?;
                if let Some(list) = &create_checkpoints {
                    crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, context_id, list).await?;
                }
            }
            let (params, a_lock, a_unlock) =
                super::ops_w12_writes::plan_graded_create(input, context_id, final_ws == "active", for_checkpoints)?;
            if a_lock != lock_at || a_unlock != delayed_post_at {
                return Err(Fallback("graphql: CreateDiscussionTopic assignment dates differ"));
            }
            let acct = Target::account(&env, course_meta.as_ref().map_or(0, |c| c.account_id))
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            let api = super::ops_w12_writes::run_graded_create(
                req,
                params,
                context_id,
                stored_message.map(str::to_string),
                for_checkpoints,
            )
            .await?;
            let asg_id = api
                .get("id")
                .and_then(Value::as_i64)
                .ok_or(Fallback::AFTER_WRITE)?;
            Some((asg_id, api, checkpoints))
        }
        None => None,
    };

    // 10. Perform DB writes.
    if is_announcement {
        // after a graded create above, a fallback would redo it
        update_user_ann_lock_pref(req, !input_locked.unwrap_or(false), now)
            .await
            .map_err(|f| if graded.is_some() { Fallback::after_write(f) } else { f })?;
    }

    let sync_attachment_locked =
        (!is_announcement && final_ws == "unpublished") || should_not_post_yet || should_lock_yet;
    // author has no initial-post hold on own new topic; a group discussion's author isn't subscribed
    let author_subscribed = !is_announcement && group_category_id.is_none();

    let topic_id = gw10::insert_gql_discussion_topic(
        pool,
        &gw10::CreateGqlTopicInput {
            context_type,
            context_id,
            root_account_id,
            user_id: req.user_id,
            is_announcement,
            title: stored_title,
            message: stored_message,
            workflow_state: final_ws,
            discussion_type,
            delayed_post_at,
            lock_at,
            todo_date: if is_announcement { None } else { todo_date },
            attachment_id: file_id,
            sync_attachment_locked,
            podcast_enabled,
            podcast_has_student_posts,
            require_initial_post,
            locked: final_locked,
            allow_rating,
            only_graders_can_rate,
            only_visible_to_overrides,
            sort_order,
            sort_order_locked,
            expanded,
            expanded_locked,
            anonymous_state: if is_announcement { None } else { anonymous_state },
            is_anonymous_author: !is_announcement && is_anonymous_author_in,
            is_section_specific,
            section_ids: &section_ids,
            author_subscribed,
            announcement_participant_ids: &ann_part_ids,
            assignment_id: graded.as_ref().map(|(id, _, _)| *id),
            group_category_id,
            root_topic_id: None,
            subtopics_refreshed: group_category_id.is_some(),
            now,
        },
    )
    .await
    .map_err(db_err)?;

    if let Some(run_at) = delayed_post_at {
        enqueue_delayed_post_job(pool, is_announcement, topic_id, run_at, now).await?;
    }
    // `refresh_subtopics`: each group's child topic copies a few of the root's attributes
    if let Some(groups) = &sub_groups {
        refresh_subtopics(pool, topic_id, group_category_id, groups, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(list) = &create_overrides {
        super::ops_w12_writes::apply_ungraded_overrides(req, context_id, topic_id, list).await.map_err(Fallback::after_write)?;
        super::ops_w12_writes::version_ungraded_overrides(req, topic_id, &[], now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if should_send_to_stream && !stream_recips.is_empty() {
        if let Some(fresh_topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? {
            if let Some(extra) = gw7::stream_topic_extra(pool, topic_id).await.map_err(db_err)? {
                let course_short = match &course_meta {
                    Some(c) => gw12::course_short_name(pool, c.id).await.map_err(db_err)?,
                    None => None,
                };
                let ctx_short_name = match context_type {
                    // `Course#short_name` is `course_code`.
                    "Course" => course_short.as_deref().unwrap_or(""),
                    "Group" => group_ctx
                        .as_ref()
                        .and_then(|g| g.name.as_deref())
                        .unwrap_or(""),
                    _ => "",
                };
                let yaml = build_topic_stream_item_yaml_ext(
                    &fresh_topic,
                    &extra,
                    0,
                    &[],
                    ctx_short_name,
                    None,
                    att_row.as_ref().map(|a| (a.id, a.display_name.as_deref())),
                    if zone.is_utc() { crate::routes::graphql::StreamTimes::Plain } else { crate::routes::graphql::StreamTimes::Fresh(&zone) },
                );
                let read_states = gw7::topic_participant_read_states(pool, topic_id, &stream_recips)
                    .await
                    .map_err(db_err)?;
                gw7::upsert_discussion_topic_stream_item(
                    pool,
                    topic_id,
                    context_type,
                    context_id,
                    &yaml,
                    &stream_recips,
                    &read_states,
                    now,
                )
                .await
                .map_err(db_err)?;
            }
        }
    }

    if let Some(b) = ann_broadcast {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, topic_id, stored_title, stored_message, now).await?;
    }

    // 11. Build GraphQL response.
    // the checkpoints save after the topic (its stream item is already built)
    if let (Some(list), Some((asg_id, _, _))) = (&create_checkpoints, &graded) {
        let root = course_meta.as_ref().map_or(root_account_id, |c| c.root_account_id);
        let mut required = 0;
        for c in list {
            crate::routes::assignments::checkpoints::create_discussion_checkpoint(
                &req.call, context_id, root, *asg_id, topic_id, required, c, now,
            )
            .await.map_err(Fallback::after_write)?;
            if c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY {
                required = c.replies_required;
            }
        }
        // the required-replies `update!` saves the topic, refreshing its children
        if let Some(groups) = &sub_groups {
            refresh_subtopics(pool, topic_id, group_category_id, groups, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }
    let mut dt_obj = Map::new();
    dt_obj.insert("_id".into(), Value::String(topic_id.to_string()));
    if widget {
        dt_obj.insert("title".into(), Value::String(stored_title.to_string()));
        typename(&mut dt_obj, apollo, "Discussion");
    } else {
        dt_obj.insert("contextType".into(), Value::String(context_type.to_string()));
        dt_obj.insert("title".into(), Value::String(stored_title.to_string()));
        dt_obj.insert(
            "message".into(),
            match &lock_message {
                Some(m) => Value::String(m.clone()),
                None => stored_message.map_or(Value::Null, |m| Value::String(m.to_string())),
            },
        );
        dt_obj.insert("published".into(), Value::Bool(effective_published));
        dt_obj.insert("requireInitialPost".into(), Value::Bool(require_initial_post));
        dt_obj.insert(
            "anonymousState".into(),
            if is_announcement {
                Value::Null
            } else {
                anonymous_state.map_or(Value::Null, |s| Value::String(s.to_string()))
            },
        );
        // `DateTimeType` writes `Time.zone`'s offset
        let in_zone = |t: Option<NaiveDateTime>| t.map_or(Value::Null, |t| Value::String(crate::page::env_helpers::iso8601_in(&zone, t)));
        dt_obj.insert("delayedPostAt".into(), in_zone(delayed_post_at));
        dt_obj.insert("lockAt".into(), in_zone(lock_at));
        dt_obj.insert(
            "discussionType".into(),
            Value::String(discussion_type.to_string()),
        );
        dt_obj.insert(
            "isAnonymousAuthor".into(),
            Value::Bool(!is_announcement && is_anonymous_author_in),
        );
        dt_obj.insert("allowRating".into(), Value::Bool(allow_rating));
        dt_obj.insert(
            "onlyGradersCanRate".into(),
            Value::Bool(only_graders_can_rate),
        );
        dt_obj.insert(
            "onlyVisibleToOverrides".into(),
            Value::Bool(only_visible_to_overrides),
        );
        dt_obj.insert(
            "todoDate".into(),
            in_zone(if is_announcement { None } else { todo_date }),
        );
        dt_obj.insert("podcastEnabled".into(), Value::Bool(podcast_enabled));
        dt_obj.insert(
            "podcastHasStudentPosts".into(),
            Value::Bool(podcast_has_student_posts),
        );
        dt_obj.insert("isAnnouncement".into(), Value::Bool(is_announcement));
        let required_replies = create_checkpoints
            .as_ref()
            .and_then(|l| l.iter().find(|c| c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY))
            .map_or(0, |c| c.replies_required);
        dt_obj.insert("replyToEntryRequiredCount".into(), json!(required_replies));
        dt_obj.insert("expanded".into(), Value::Bool(expanded));
        dt_obj.insert("expandedLocked".into(), Value::Bool(expanded_locked));
        dt_obj.insert("sortOrder".into(), Value::String(sort_order.to_string()));
        dt_obj.insert("sortOrderLocked".into(), Value::Bool(sort_order_locked));
        let assignment_json = match &graded {
            Some((asg_id, api, checkpoints)) => {
                super::ops_w12_writes::graded_topic_assignment_json(req, *asg_id, api, *checkpoints, true).await.map_err(crate::api::Fallback::after_write)?
            }
            None => Value::Null,
        };
        dt_obj.insert("assignment".into(), assignment_json);

        let att_val = if let Some(att) = att_row {
            let is_att_admin = match att.context_type.as_str() {
                "Course" if course_meta.as_ref().is_some_and(|c| c.id == att.context_id) => {
                    course_files_admin
                }
                "Group" if group_ctx.as_ref().is_some_and(|g| g.id == att.context_id) => {
                    group_files_admin
                }
                "User" if att.context_id == req.user_id => true,
                _ => false,
            };
            edit_v2_attachment_json(req, &att, is_att_admin, sync_attachment_locked, disable_uuid_verifier, apollo, now).await?
        } else {
            Value::Null
        };
        dt_obj.insert("attachment".into(), att_val);
        typename(&mut dt_obj, apollo, "Discussion");
    }

    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(dt_obj));
    payload.insert("errors".into(), Value::Null);
    typename(&mut payload, apollo, "CreateDiscussionTopicPayload");
    let mut data = Map::new();
    data.insert("createDiscussionTopic".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// Wave 11: GetEducatorCourses
// ============================================================================

async fn get_educator_courses(req: &GqlRequest, apollo: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let mut courses = gw10::currentish_courses_for_user(pool, req.user_id)
        .await
        .map_err(db_err)?;

    // Check course_nicknames preference for sorting parity with `course.nickname_for(current_user)`.
    let mut nicknames: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    if let Some(pref_row) = ddb::get_pref_value(pool, req.user_id, "course_nicknames", None)
        .await
        .map_err(db_err)?
    {
        if let Some(raw) = pref_row.value.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Ok(YVal::Hash(pairs)) = yaml::decode(raw) {
                for (k, v) in pairs {
                    let cid = match k {
                        YVal::Int(i) => Some(i),
                        YVal::Str(s) | YVal::Symbol(s) => s.parse::<i64>().ok(),
                        _ => None,
                    };
                    if let (Some(id), YVal::Str(nick)) = (cid, v) {
                        if !nick.is_empty() {
                            nicknames.insert(id, nick);
                        }
                    }
                }
            }
        }
    }

    if courses.len() > 1 {
        let any_non_ascii = courses.iter().any(|c| {
            let label = nicknames.get(&c.id).map(String::as_str).unwrap_or(&c.name);
            !label.is_ascii()
        });
        if any_non_ascii {
            return Err(Fallback("graphql: GetEducatorCourses non-ascii collation"));
        }
        courses.sort_by(|a, b| {
            let la = nicknames.get(&a.id).map(String::as_str).unwrap_or(&a.name);
            let lb = nicknames.get(&b.id).map(String::as_str).unwrap_or(&b.name);
            la.to_ascii_lowercase()
                .cmp(&lb.to_ascii_lowercase())
                .then_with(|| la.cmp(lb))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    let cids_with_sis: Vec<CourseId> = courses
        .iter()
        .filter(|c| c.sis_source_id.is_some())
        .map(|c| CourseId(c.id))
        .collect();
    let mut sis_allowed = std::collections::HashSet::new();
    if !cids_with_sis.is_empty() {
        let scope = GroupScope {
            users: vec![UserId(req.user_id)],
            courses: cids_with_sis.clone(),
            ..Default::default()
        };
        let facts = load_groups(pool, &scope)
            .await
            .map_err(super::raised::db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        let allowed: Vec<i64> = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let u = Some(UserId(req.user_id));
                cids_with_sis
                    .iter()
                    .filter(|cid| {
                        facts.courses.get(cid).is_some_and(|c| {
                            p.grants(c, u, "read_sis") || p.grants(c, u, "manage_sis")
                        })
                    })
                    .map(|cid| cid.0)
                    .collect()
            })
            .await
            .map_err(super::raised::db_err)?;
        sis_allowed.extend(allowed);
    }

    let mut nodes = Vec::with_capacity(courses.len());
    for c in courses {
        let term_val = match c.term_name {
            Some(tn) => {
                let mut tm = Map::new();
                tm.insert("name".into(), Value::String(tn));
                typename(&mut tm, apollo, "Term");
                Value::Object(tm)
            }
            None => Value::Null,
        };
        let sis_val = match c.sis_source_id {
            Some(s) if sis_allowed.contains(&c.id) => Value::String(s),
            _ => Value::Null,
        };
        let mut cm = Map::new();
        cm.insert("_id".into(), Value::String(c.id.to_string()));
        cm.insert("name".into(), Value::String(c.name));
        cm.insert(
            "courseCode".into(),
            c.course_code.map_or(Value::Null, Value::String),
        );
        cm.insert("sisId".into(), sis_val);
        cm.insert("term".into(), term_val);
        typename(&mut cm, apollo, "Course");
        nodes.push(Value::Object(cm));
    }

    let mut data = Map::new();
    data.insert("allCourses".into(), Value::Array(nodes));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// Wave 11: UpdateDiscussionEntry, DeleteDiscussionEntry, RestoreDeletedDiscussionEntry
// ============================================================================

fn entry_mut_validation_error(
    req: &GqlRequest,
    apollo: bool,
    field: &str,
    payload_ty: &str,
    attr: &str,
    msg: &str,
) -> Outcome {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String(attr.into()));
    err.insert("message".into(), Value::String(msg.into()));
    typename(&mut err, apollo, "ValidationError");
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    typename(&mut payload, apollo, payload_ty);
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn enqueue_mv_update(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(
            "DiscussionTopic::MaterializedView",
            topic_id,
            "update_materialized_view",
        )
        .kwargs(vec![(
            "xlog_location".into(),
            canvas_jobs::ruby::RubyValue::Nil,
        )]),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("materialized_discussion:{topic_id}")),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(db_err)?;
    // write-safety: singleton job; Rails' rerun updates the same row
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map(|_| ())
        .map_err(Fallback::after_write)
}

fn clean_entry_message_for_update(raw: &str) -> Result<String, Fallback> {
    if raw.contains("data-mention")
        || raw.contains("/files/")
        || raw.contains("data-api-endpoint")
        || raw.contains("instructure_file_link")
        || raw.contains("media_comment")
        || raw.contains(" id=")
        || raw.contains("\tid=")
    {
        return Err(Fallback("graphql: UpdateDiscussionEntry complex html"));
    }
    canvas_a11y::sanitize::clean_canvas(raw)
        .map_err(|_| Fallback("graphql: UpdateDiscussionEntry sanitize"))
}

async fn update_discussion_entry_op(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(entry_id) = parse_id_var(
        req.variables.get("discussionEntryId"),
        "DiscussionEntry",
        "graphql: UpdateDiscussionEntry invalid id",
    )?
    else {
        return Err(Fallback("graphql: UpdateDiscussionEntry missing id"));
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return root_field_error(req, "updateDiscussionEntry", "not found");
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return Err(Fallback("graphql: UpdateDiscussionEntry topic not found"));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: UpdateDiscussionEntry topic not found"));
    };
    let ctx = resolve_topic_context(pool, &topic).await?;

    let mut scope = GroupScope {
        users: vec![UserId(req.user_id)],
        ..Default::default()
    };
    if let Some(c) = &ctx.course {
        scope.courses.push(CourseId(c.id));
    }
    if let Some(g) = &ctx.group {
        scope.groups.push(g.id);
    }
    scope.accounts.push(AccountId(ctx.root_account_id));
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let mut cw_topic_ids = vec![topic.id];
    cw_topic_ids.extend(topic.root_topic_id);
    let cw_scope = CourseworkScope {
        discussion_topics: cw_topic_ids,
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_update, can_pin, can_attach) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let pe = PolicyEntry {
                id: entry.id,
                discussion_topic_id: topic.id,
                user_id: entry.user_id.map(UserId),
                workflow_state: entry
                    .workflow_state
                    .clone()
                    .unwrap_or_else(|| "active".to_string()),
            };
            (
                p.grants(&pe, Some(uid), "read"),
                p.grants(&pe, Some(uid), "update"),
                p.grants(&pe, Some(uid), "pin"),
                p.grants(&pe, Some(uid), "attach"),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return root_field_error(req, "updateDiscussionEntry", "not found");
    }
    if !can_update {
        return entry_mut_validation_error(
            req,
            apollo,
            "updateDiscussionEntry",
            "UpdateDiscussionEntryPayload",
            "message",
            "Insufficient Permissions",
        );
    }

    let mut new_pin_type = entry.pin_type.clone();
    let mut new_pinned_by_id = entry.pinned_by_id;
    if req.variables.contains_key("pinType") {
        if !can_pin {
            return entry_mut_validation_error(
                req,
                apollo,
                "updateDiscussionEntry",
                "UpdateDiscussionEntryPayload",
                "message",
                "Insufficient pin permissions",
            );
        }
        match req.variables.get("pinType") {
            // `value "none", value: nil` in `DiscussionEntryPinningType`.
            Some(Value::Null) | None => {
                new_pin_type = None;
                new_pinned_by_id = None;
            }
            Some(Value::String(pt)) if pt == "none" => {
                new_pin_type = None;
                new_pinned_by_id = None;
            }
            Some(Value::String(pt)) if pt == "thread" || pt == "reply" => {
                if pt == "thread" && entry.parent_id.is_some() {
                    return entry_mut_validation_error(
                        req,
                        apollo,
                        "updateDiscussionEntry",
                        "UpdateDiscussionEntryPayload",
                        "pinType",
                        "Pin type 'thread' can only be used for top-level entries",
                    );
                }
                let pinned_count = gw10::count_pinned_entries_in_topic(pool, topic.id)
                    .await
                    .map_err(db_err)?;
                if pinned_count >= 10 {
                    return entry_mut_validation_error(
                        req,
                        apollo,
                        "updateDiscussionEntry",
                        "UpdateDiscussionEntryPayload",
                        "message",
                        "Discussion topic has too many pinned entries",
                    );
                }
                new_pin_type = Some(pt.clone());
                new_pinned_by_id = Some(req.user_id);
            }
            _ => return Err(Fallback("graphql: UpdateDiscussionEntry invalid pinType")),
        }
    }

    let file_id = parse_id_var(
        req.variables.get("fileId"),
        "Attachment",
        "graphql: UpdateDiscussionEntry invalid fileId",
    )?;
    if file_id.is_some() && !can_attach {
        return entry_mut_validation_error(
            req,
            apollo,
            "updateDiscussionEntry",
            "UpdateDiscussionEntryPayload",
            "message",
            "Insufficient attach permissions",
        );
    }

    let (new_message, message_changed) = match req.variables.get("message") {
        Some(Value::String(raw)) => {
            let cleaned = clean_entry_message_for_update(raw)?;
            let changed = entry.message.as_deref() != Some(cleaned.as_str());
            (Some(cleaned), changed)
        }
        None | Some(Value::Null) => (entry.message.clone(), false),
        Some(_) => return Err(Fallback("graphql: UpdateDiscussionEntry non-string message")),
    };

    let remove_attachment = opt_bool_map(&req.variables, "removeAttachment")?.unwrap_or(false);
    let mut new_attachment_id = if remove_attachment {
        None
    } else {
        entry.attachment_id
    };
    if let Some(fid) = file_id {
        if new_attachment_id != Some(fid) {
            let Some(owner_id) = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)?
            else {
                return Err(Fallback("graphql: UpdateDiscussionEntry attachment not found"));
            };
            if owner_id != Some(req.user_id) {
                return Err(Fallback("graphql: UpdateDiscussionEntry attachment wrong owner"));
            }
            new_attachment_id = Some(fid);
        }
    }

    let new_quoted_entry_id = if entry.parent_id.is_some() {
        parse_id_var(
            req.variables.get("quotedEntryId"),
            "DiscussionEntry",
            "graphql: UpdateDiscussionEntry invalid quotedEntryId",
        )?
    } else {
        entry.quoted_entry_id
    };

    let att_changed = new_attachment_id != entry.attachment_id;
    let editor_changed = entry.editor_id != Some(req.user_id);
    if let Some(aid) = topic.assignment_id {
        if att_changed || gdisc::assignment_has_lti_asset_processors(pool, aid).await.map_err(db_err)? {
            return Err(Fallback("graphql: UpdateDiscussionEntry graded topic side effect"));
        }
    }
    if message_changed
        && entry.message.as_deref().is_some_and(|m| m.contains("data-mention"))
    {
        return Err(Fallback("graphql: UpdateDiscussionEntry existing mentions"));
    }

    // Precheck timezone / view_entries BEFORE writing.
    if view_entries(req, &topic, &[&entry], "read", false, true, apollo)
        .await?
        .is_none()
    {
        return Err(Fallback("graphql: UpdateDiscussionEntry precheck"));
    }
    let touch_topic = message_changed || att_changed || editor_changed;
    if touch_topic
        && dstore::find_materialized_view(pool, topic.id)
            .await
            .map_err(db_err)?
            .is_none()
    {
        return Err(Fallback("graphql: UpdateDiscussionEntry missing mv"));
    }

    gw10::update_discussion_entry(
        pool,
        &gw10::UpdateEntryInput {
            entry_id: entry.id,
            topic_id: topic.id,
            root_topic_id: topic.root_topic_id,
            root_account_id: topic.root_account_id,
            editor_id: req.user_id,
            old_message: entry.message.as_deref(),
            old_updated_at: entry.updated_at,
            new_message: new_message.as_deref(),
            message_changed,
            new_attachment_id,
            new_quoted_entry_id,
            new_pin_type: new_pin_type.as_deref(),
            new_pinned_by_id,
            touch_topic,
            now,
        },
    )
    .await
    .map_err(db_err)?;

    if touch_topic {
        enqueue_mv_update(pool, topic.id, now).await?;
    }

    let Some(fresh) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&fresh], "read", true, true, apollo)
        .await
        .map_err(crate::api::Fallback::after_write)?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    payload.insert("errors".into(), Value::Null);
    typename(&mut payload, apollo, "UpdateDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn delete_discussion_entry_op(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(entry_id) = parse_id_var(
        req.variables.get("id"),
        "DiscussionEntry",
        "graphql: DeleteDiscussionEntry invalid id",
    )?
    else {
        return Err(Fallback("graphql: DeleteDiscussionEntry missing id"));
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return root_field_error(req, "deleteDiscussionEntry", "not found");
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return Err(Fallback("graphql: DeleteDiscussionEntry topic not found"));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: DeleteDiscussionEntry topic not found"));
    };
    let ctx = resolve_topic_context(pool, &topic).await?;

    let mut scope = GroupScope {
        users: vec![UserId(req.user_id)],
        ..Default::default()
    };
    if let Some(c) = &ctx.course {
        scope.courses.push(CourseId(c.id));
    }
    if let Some(g) = &ctx.group {
        scope.groups.push(g.id);
    }
    scope.accounts.push(AccountId(ctx.root_account_id));
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let mut cw_topic_ids = vec![topic.id];
    cw_topic_ids.extend(topic.root_topic_id);
    let cw_scope = CourseworkScope {
        discussion_topics: cw_topic_ids,
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_delete) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let pe = PolicyEntry {
                id: entry.id,
                discussion_topic_id: topic.id,
                user_id: entry.user_id.map(UserId),
                workflow_state: entry
                    .workflow_state
                    .clone()
                    .unwrap_or_else(|| "active".to_string()),
            };
            (
                p.grants(&pe, Some(uid), "read"),
                p.grants(&pe, Some(uid), "delete"),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return root_field_error(req, "deleteDiscussionEntry", "not found");
    }
    if !can_delete {
        return entry_mut_validation_error(
            req,
            apollo,
            "deleteDiscussionEntry",
            "DeleteDiscussionEntryPayload",
            "base",
            "Insufficient permissions",
        );
    }

    if topic.assignment_id.is_some()
        || topic.require_initial_post
        || gw7::has_context_module_tags_for_topics(pool, &[topic.id])
            .await
            .map_err(db_err)?
    {
        return Err(Fallback("graphql: DeleteDiscussionEntry complex side effect"));
    }
    if dstore::find_materialized_view(pool, topic.id)
        .await
        .map_err(db_err)?
        .is_none()
    {
        return Err(Fallback("graphql: DeleteDiscussionEntry missing mv"));
    }
    if view_entries(req, &topic, &[&entry], "read", false, true, apollo)
        .await?
        .is_none()
    {
        return Err(Fallback("graphql: DeleteDiscussionEntry precheck"));
    }

    gw10::soft_delete_discussion_entry(
        pool,
        entry.id,
        topic.id,
        topic.root_topic_id,
        req.user_id,
        now,
    )
    .await
    .map_err(db_err)?;
    enqueue_mv_update(pool, topic.id, now).await?;

    let Some(fresh) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&fresh], "read", true, true, apollo)
        .await
        .map_err(crate::api::Fallback::after_write)?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    payload.insert("errors".into(), Value::Null);
    typename(&mut payload, apollo, "DeleteDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("deleteDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn restore_deleted_discussion_entry_op(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(entry_id) = parse_id_var(
        req.variables.get("discussionEntryId"),
        "DiscussionEntry",
        "graphql: RestoreDeletedDiscussionEntry invalid id",
    )?
    else {
        return Err(Fallback("graphql: RestoreDeletedDiscussionEntry missing id"));
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        // `RecordNotFound`, which this mutation doesn't rescue: the API 404
        return Err(Fallback::NOT_FOUND);
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return Err(Fallback("graphql: RestoreDeletedDiscussionEntry topic not found"));
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: RestoreDeletedDiscussionEntry topic not found"));
    };
    let ctx = resolve_topic_context(pool, &topic).await?;

    let env = flag_env(&req.call).await?;
    let target = match topic.context_type.as_str() {
        "Course" => Target::load(&env, canvas_db::feature_flags::ContextRef::Course(topic.context_id))
            .await
            .map_err(super::raised::db_err)?
            .ok_or(Fallback("graphql: RestoreDeletedDiscussionEntry missing target"))?,
        "Group" => {
            if let Some(c) = &ctx.course {
                Target::load(&env, canvas_db::feature_flags::ContextRef::Course(c.id))
                    .await
                    .map_err(super::raised::db_err)?
                    .ok_or(Fallback("graphql: RestoreDeletedDiscussionEntry missing target"))?
            } else {
                Target::account(&env, ctx.root_account_id)
                    .await
                    .map_err(super::raised::db_err)?
            }
        }
        _ => return Err(Fallback("graphql: RestoreDeletedDiscussionEntry unsupported context")),
    };
    if !env
        .feature_enabled(&target, "restore_discussion_entry")
        .await
        .unwrap_or(false)
    {
        return entry_mut_validation_error(
            req,
            apollo,
            "restoreDeletedDiscussionEntry",
            "RestoreDeletedDiscussionEntryPayload",
            "message",
            "Insufficient Permissions",
        );
    }

    let mut scope = GroupScope {
        users: vec![UserId(req.user_id)],
        ..Default::default()
    };
    if let Some(c) = &ctx.course {
        scope.courses.push(CourseId(c.id));
    }
    if let Some(g) = &ctx.group {
        scope.groups.push(g.id);
    }
    scope.accounts.push(AccountId(ctx.root_account_id));
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let mut cw_topic_ids = vec![topic.id];
    cw_topic_ids.extend(topic.root_topic_id);
    let cw_scope = CourseworkScope {
        discussion_topics: cw_topic_ids,
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_update) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let pe = PolicyEntry {
                id: entry.id,
                discussion_topic_id: topic.id,
                user_id: entry.user_id.map(UserId),
                workflow_state: entry
                    .workflow_state
                    .clone()
                    .unwrap_or_else(|| "active".to_string()),
            };
            (
                p.grants(&pe, Some(uid), "read"),
                p.grants(&pe, Some(uid), "update"),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        // `RecordNotFound`, which this mutation doesn't rescue: the API 404
        return Err(Fallback::NOT_FOUND);
    }
    if !can_update {
        return entry_mut_validation_error(
            req,
            apollo,
            "restoreDeletedDiscussionEntry",
            "RestoreDeletedDiscussionEntryPayload",
            "message",
            "Insufficient Permissions",
        );
    }
    if !entry.deleted() {
        return entry_mut_validation_error(
            req,
            apollo,
            "restoreDeletedDiscussionEntry",
            "RestoreDeletedDiscussionEntryPayload",
            "message",
            "Discussion entry is not deleted",
        );
    }
    if let Some(aid) = topic.assignment_id {
        if gdisc::assignment_has_lti_asset_processors(pool, aid)
            .await
            .map_err(db_err)?
        {
            return Err(Fallback("graphql: RestoreDeletedDiscussionEntry lti asset processor"));
        }
    }
    if dstore::find_materialized_view(pool, topic.id)
        .await
        .map_err(db_err)?
        .is_none()
    {
        return Err(Fallback("graphql: RestoreDeletedDiscussionEntry missing mv"));
    }
    if view_entries(req, &topic, &[&entry], "read", false, true, apollo)
        .await?
        .is_none()
    {
        return Err(Fallback("graphql: RestoreDeletedDiscussionEntry precheck"));
    }

    gw10::restore_deleted_discussion_entry(pool, entry.id, topic.id, topic.root_topic_id, now)
        .await
        .map_err(db_err)?;
    enqueue_mv_update(pool, topic.id, now).await?;

    let Some(fresh) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(Fallback::after_write(Fallback("graphql: RestoreDeletedDiscussionEntry vanished")));
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&fresh], "read", true, true, apollo).await.map_err(Fallback::after_write)?
    else {
        return Err(Fallback::after_write(Fallback("graphql: RestoreDeletedDiscussionEntry lost read")));
    };
    let mut payload = Map::new();
    payload.insert("discussionEntry".into(), nodes.remove(0));
    payload.insert("errors".into(), Value::Null);
    typename(&mut payload, apollo, "RestoreDeletedDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("restoreDeletedDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// Wave 12: UpdateDiscussionTopic (edit_v2), plain course topics only
// ============================================================================

/// `Mutations::UpdateDiscussionTopic` for a published, ungraded, ungrouped
/// course topic (no attachment, sections, overrides, modules, blueprint or
/// notifications), the edit page's plain save. Everything else falls back.
async fn update_discussion_topic(req: &GqlRequest) -> Outcome {
    let vars = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let fb = |r: &'static str| Err(Fallback(r));
    let nonempty = |k: &str| match vars.get(k) {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    };
    // `setCheckpoints: false` runs `DiscussionCheckpointDeleterService`; true does nothing
    // (`input.key?(:set_checkpoints) && !input[:set_checkpoints]`: null deletes too)
    let delete_checkpoints = match vars.get("setCheckpoints") {
        None | Some(Value::Bool(true)) => false,
        Some(Value::Bool(false)) | Some(Value::Null) => true,
        Some(_) => return fb("graphql: UpdateDiscussionTopic setCheckpoints"),
    };

    // A graded topic's `assignment` input runs `UpdateAssignment` (ported for
    // an existing assignment, after the early `save!` a `groupCategoryId` key makes).
    let graded_input = match vars.get("assignment") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) if !m.is_empty() => Some(m),
        Some(_) => return fb("graphql: UpdateDiscussionTopic assignment"),
    };
    if graded_input.is_some() && !vars.contains_key("groupCategoryId") {
        return fb("graphql: UpdateDiscussionTopic assignment without early save");
    }
    if delete_checkpoints && (graded_input.is_none() || nonempty("checkpoints")) {
        return fb("graphql: UpdateDiscussionTopic delete checkpoints");
    }
    // checkpoints of an already checkpointed topic (`DiscussionCheckpointUpdaterService`)
    let update_checkpoints = if nonempty("checkpoints") {
        if graded_input.is_none_or(|g| g.get("forCheckpoints") != Some(&Value::Bool(true))) {
            return fb("graphql: UpdateDiscussionTopic checkpoints");
        }
        Some(super::ops_w12_writes::parse_checkpoints(vars.get("checkpoints").unwrap_or(&Value::Null))?)
    } else {
        None
    };
    // `groupCategoryId`: the topic's group category (a key with null clears it)
    let input_group_category: Option<Option<i64>> = match vars.get("groupCategoryId") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => Some(Some(s.trim().parse().map_err(|_| Fallback("graphql: UpdateDiscussionTopic groupCategoryId"))?)),
        Some(_) => return fb("graphql: UpdateDiscussionTopic groupCategoryId"),
    };
    let ungraded_overrides = match vars.get("ungradedDiscussionOverrides") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => Some(a.clone()),
        Some(_) => return fb("graphql: UpdateDiscussionTopic overrides"),
    };
    let notify_users = matches!(vars.get("notifyUsers"), Some(Value::Bool(true)));
    if !matches!(vars.get("anonymousState"), None | Some(Value::Null)) {
        return fb("graphql: UpdateDiscussionTopic anonymousState");
    }
    // `fileId`: a file of the user's own, attached to a topic without one
    let file_id = match vars.get("fileId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().parse::<i64>().map_err(|_| Fallback("graphql: UpdateDiscussionTopic fileId"))?),
        Some(_) => return fb("graphql: UpdateDiscussionTopic fileId"),
    };
    if !matches!(vars.get("specificSections"), None | Some(Value::Null))
        && vars.get("specificSections").and_then(Value::as_str) != Some("all")
    {
        return fb("graphql: UpdateDiscussionTopic sections");
    }
    let topic_id = parse_id_var(
        vars.get("discussionTopicId"),
        "DiscussionTopic",
        "graphql: UpdateDiscussionTopic bad id",
    )?
    .ok_or(Fallback("graphql: UpdateDiscussionTopic bad id"))?;
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return root_field_error(req, "updateDiscussionTopic", "not found");
    };
    // an ungraded topic given an assignment creates one (`CreateAssignment`)
    let creating_assignment = topic.assignment_id.is_none()
        && graded_input.is_some_and(|g| !matches!(g.get("setAssignment"), Some(Value::Bool(false))));
    let state_reason = if topic.context_type != "Course" {
        Some("graphql: UpdateDiscussionTopic topic state: context")
    } else if topic.is_announcement() && (topic.workflow_state != "active" || topic.is_section_specific) {
        Some("graphql: UpdateDiscussionTopic topic state: announcement")
    } else if notify_users && !topic.is_announcement() {
        // `notify_users` re-sends `new_discussion_topic`
        Some("graphql: UpdateDiscussionTopic notifyUsers")
    } else if topic.workflow_state == "unpublished" && vars.get("published") == Some(&Value::Bool(true)) {
        // `publish!` sends the new topic's notifications
        Some("graphql: UpdateDiscussionTopic publish")
    } else if !matches!(topic.workflow_state.as_str(), "active" | "unpublished" | "post_delayed") {
        Some("graphql: UpdateDiscussionTopic topic state: unpublished")
    } else if topic.root_topic_id.is_some() {
        Some("graphql: UpdateDiscussionTopic topic state: child topic")
    } else if topic.assignment_id.is_some() != graded_input.is_some() && !creating_assignment {
        Some("graphql: UpdateDiscussionTopic topic state: graded conversion")
    } else if topic.is_section_specific {
        Some("graphql: UpdateDiscussionTopic topic state: section specific")
    } else if topic.locked {
        Some("graphql: UpdateDiscussionTopic topic state: locked")
    } else {
        None
    };
    if let Some(r) = state_reason {
        return fb(r);
    }
    let guards = gw12::topic_update_guards(pool, topic.id).await.map_err(db_err)?;
    // Rails keeps `old_assignment_id` at the current assignment once graded
    let final_group_category = input_group_category.unwrap_or(topic.group_category_id);
    let grouped = final_group_category.is_some() || topic.group_category_id.is_some();
    if (guards.old_assignment_id.is_some() && guards.old_assignment_id != topic.assignment_id)
        || guards.blueprint
        || (guards.has_child_topics && !grouped)
    {
        return fb("graphql: UpdateDiscussionTopic topic links");
    }
    let course = gdisc::find_course_meta(pool, topic.context_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: UpdateDiscussionTopic course"))?;
    // `refresh_subtopics`: the groups whose child topics the save keeps in sync
    let sub_groups = if grouped {
        if graded_input.is_some_and(|g| g.get("groupCategoryId").is_some_and(|v| !v.is_null())) {
            return fb("graphql: UpdateDiscussionTopic assignment groupCategoryId");
        }
        if final_group_category != topic.group_category_id && gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
            return fb("graphql: UpdateDiscussionTopic group category with replies");
        }
        match final_group_category {
            Some(gc) => Some(
                gw12::course_category_groups(pool, course.id, gc)
                    .await
                    .map_err(db_err)?
                    .ok_or(Fallback("graphql: UpdateDiscussionTopic groupCategoryId"))?,
            ),
            None => Some(vec![]),
        }
    } else {
        None
    };
    if !is_utc_tz(course.time_zone.as_deref()) {
        return fb("graphql: UpdateDiscussionTopic non-utc timezone");
    }
    if course.workflow_state != "available" || course.conclude_at.is_some_and(|d| d < now) {
        return fb("graphql: UpdateDiscussionTopic inactive course");
    }

    // `discussion_topic.grants_right?(current_user, :update)`
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(topic.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    coursework_facts::load(
        pool,
        &mut facts,
        &CourseworkScope { assignments: topic.assignment_id.into_iter().collect(), ..CourseworkScope::default() },
    )
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let ptopic = PolicyTopic {
        id: topic.id,
        context: TopicContext::Course(CourseId(course.id)),
        is_announcement: topic.is_announcement(),
        user_id: topic.user_id.map(UserId),
        workflow_state: topic.workflow_state.clone(),
        delayed_post_at: topic.delayed_post_at,
        unlock_at: topic.unlock_at,
        lock_at: topic.lock_at,
        locked: topic.locked,
        could_be_locked: topic.could_be_locked,
        assignment_id: topic.assignment_id,
        root_topic_id: None,
        group_category_id: None,
        allow_rating: topic.allow_rating,
        only_graders_can_rate: topic.only_graders_can_rate,
        is_section_specific: false,
        only_visible_to_overrides: topic.only_visible_to_overrides,
        // only `reply` reads these, and nothing asks it here
        threaded_or_has_replies: false,
        has_checkpoints: false,
    };
    let (can_update, can_attach) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            (p.grants(&ptopic, Some(UserId(req.user_id)), "update"), p.grants(&ptopic, Some(UserId(req.user_id)), "attach"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_update {
        return root_field_error(req, "updateDiscussionTopic", "insufficient permission");
    }
    let new_file = match file_id {
        Some(fid) if Some(fid) != topic.attachment_id => {
            if !can_attach {
                return fb("graphql: UpdateDiscussionTopic attach permission");
            }
            let att = gdisc::attachments_by_ids(pool, &[fid])
                .await
                .map_err(db_err)?
                .remove(&fid)
                .ok_or(Fallback("graphql: UpdateDiscussionTopic fileId"))?;
            // `raise ActiveRecord::RecordNotFound unless attachment.user == current_user`
            if gw7::find_attachment_owner(pool, fid).await.map_err(db_err)?.flatten() != Some(req.user_id) {
                return fb("graphql: UpdateDiscussionTopic fileId owner");
            }
            Some(att)
        }
        _ => None,
    };
    // `remove_attachment` runs after `file_id`, so it wins
    let remove_attachment = match vars.get("removeAttachment") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return fb("graphql: UpdateDiscussionTopic removeAttachment"),
    };
    let new_file = if remove_attachment { None } else { new_file };
    let kept_file = match topic.attachment_id {
        Some(old) if !remove_attachment && new_file.is_none() => {
            // `sync_attachment_with_publish_state` would relock it on a lock change
            if vars.get("locked").and_then(Value::as_bool).is_some_and(|l| l != topic.locked) {
                return fb("graphql: UpdateDiscussionTopic kept attachment lock change");
            }
            Some(
                gdisc::attachments_by_ids(pool, &[old])
                    .await
                    .map_err(db_err)?
                    .remove(&old)
                    .ok_or(Fallback("graphql: UpdateDiscussionTopic kept attachment"))?,
            )
        }
        _ => None,
    };
    // `Announcement`'s own policy is planned once the new dates are known
    if topic.is_announcement() {
        // `respect_context_lock_rules` would lock it on save
        if canvas_db::notify_store::course_locks_announcements(pool, course.id).await.map_err(db_err)? {
            return fb("graphql: UpdateDiscussionTopic announcement lock rules");
        }
    } else if gw7::has_any_notification(
        pool,
        &["New Discussion Topic", "New Announcement", "Announcement Created By You"],
    )
    .await
    .map_err(db_err)?
    {
        return fb("graphql: UpdateDiscussionTopic broadcast notification");
    }

    // published: "still published" (`last_reply_at = Time.zone.now`), or
    // `unpublish!` on a topic that already is (it only saves again)
    let unpublished = topic.workflow_state == "unpublished";
    // `published: true` makes a post_delayed topic active before the dates run;
    // without it, it stays post_delayed whatever the dates say
    let stays_delayed =
        topic.workflow_state == "post_delayed" && vars.get("published") != Some(&Value::Bool(true));
    match vars.get("published") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) if unpublished => {}
        Some(_) => return fb("graphql: UpdateDiscussionTopic publish change"),
    }
    if unpublished && (file_id.is_some() || topic.is_announcement()) {
        return fb("graphql: UpdateDiscussionTopic unpublished file");
    }
    let last_reply_at = if vars.get("published") == Some(&Value::Bool(true)) {
        Some(now)
    } else {
        topic.last_reply_at
    };

    // discussion type
    let discussion_type = match vars.get("discussionType") {
        None | Some(Value::Null) => topic.discussion_type.clone().unwrap_or_else(|| "threaded".into()),
        Some(Value::String(s)) if s == "threaded" || s == "not_threaded" || s == "side_comment" || s == "flat" => {
            if s == "not_threaded" && guards.has_threaded_entries {
                return fb("graphql: UpdateDiscussionTopic threaded replies");
            }
            s.clone()
        }
        Some(_) => return fb("graphql: UpdateDiscussionTopic discussionType"),
    };
    if topic.discussion_type.is_none() && vars.get("discussionType").is_none_or(Value::is_null) {
        return fb("graphql: UpdateDiscussionTopic default discussion type");
    }

    let bool_in = |k: &str, cur: bool| -> Result<bool, Fallback> {
        match vars.get(k) {
            None => Ok(cur),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(Fallback("graphql: UpdateDiscussionTopic non-boolean var")),
        }
    };
    let expanded = bool_in("expanded", topic.expanded)?;
    let expanded_locked = bool_in("expandedLocked", topic.expanded_locked)?;
    if expanded_locked && !expanded {
        return fb("graphql: UpdateDiscussionTopic collapsed locked");
    }
    let require_initial_post = bool_in("requireInitialPost", topic.require_initial_post)?;
    if require_initial_post {
        return fb("graphql: UpdateDiscussionTopic require initial post");
    }
    let allow_rating = bool_in("allowRating", topic.allow_rating)?;
    let only_graders_can_rate = bool_in("onlyGradersCanRate", topic.only_graders_can_rate)?;
    if bool_in("onlyVisibleToOverrides", topic.only_visible_to_overrides)? != topic.only_visible_to_overrides {
        return fb("graphql: UpdateDiscussionTopic onlyVisibleToOverrides");
    }
    let podcast_enabled = bool_in("podcastEnabled", topic.podcast_enabled)?;
    let podcast_has_student_posts = bool_in("podcastHasStudentPosts", topic.podcast_has_student_posts)?;
    let sort_order_locked = bool_in("sortOrderLocked", topic.sort_order_locked)?;
    if bool_in("locked", false)? {
        return fb("graphql: UpdateDiscussionTopic lock");
    }
    let sort_order = match vars.get("sortOrder") {
        None => topic.sort_order.clone(),
        Some(Value::String(s)) if s == "asc" || s == "desc" => s.clone(),
        Some(_) => "desc".to_string(),
    };

    // title / message
    let title = match vars.get("title") {
        None => topic.title.clone().unwrap_or_default(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return fb("graphql: UpdateDiscussionTopic title"),
    };
    if title.trim().is_empty() {
        return fb("graphql: UpdateDiscussionTopic blank title");
    }
    if title.chars().count() > 255 {
        return fb("graphql: UpdateDiscussionTopic title too long");
    }
    let req_host = req.call.origin.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("");
    let message: Option<String> = match vars.get("message") {
        None => topic.message.clone(),
        Some(Value::Null) => {
            if topic.message.as_deref().is_some_and(|m| !m.trim().is_empty()) {
                Some(String::new())
            } else {
                topic.message.clone()
            }
        }
        Some(Value::String(m)) => {
            if !m.is_empty() && !safe_entry_html(m, req_host) {
                return fb("graphql: UpdateDiscussionTopic html sanitize");
            }
            if m.trim().is_empty() && topic.message.as_deref().is_none_or(|t| t.trim().is_empty()) {
                topic.message.clone()
            } else {
                Some(m.clone())
            }
        }
        Some(_) => return fb("graphql: UpdateDiscussionTopic message"),
    };

    // dates
    let dt_in = |k: &str, cur: Option<NaiveDateTime>| -> Result<Option<NaiveDateTime>, Fallback> {
        if vars.contains_key(k) { opt_dt_map(vars, k) } else { Ok(cur) }
    };
    let todo_date = dt_in("todoDate", topic.todo_date)?;
    if todo_date.is_some() {
        return fb("graphql: UpdateDiscussionTopic todo date");
    }
    // `delayed_post_at=` writes `unlock_at` too; the reader prefers `unlock_at`.
    let cur_delayed = topic.unlock_at.or(topic.delayed_post_at);
    let delayed_post_at = dt_in("delayedPostAt", cur_delayed)?;
    let unlock_at = if vars.contains_key("delayedPostAt") { delayed_post_at } else { topic.unlock_at };
    let lock_at = dt_in("lockAt", topic.lock_at)?;
    // `not_available_anymore?`: only admins get the stream item
    let admins_only = lock_at.is_some_and(|d| d < now);
    // `process_future_date_inputs`: a published topic posting later is post_delayed
    // only an active topic moves to post_delayed
    let post_delayed = stays_delayed || (!unpublished && delayed_post_at.is_some_and(|d| d > now));
    let delayed_changed = delayed_post_at != cur_delayed;
    // `not_available_yet?` reads the date, not the state
    let not_yet = delayed_post_at.is_some_and(|d| d > now);
    // `process_future_date_inputs` moves an active topic to post_delayed only
    // when a date changed; an unchanged future date keeps it active
    if post_delayed && !delayed_changed && !stays_delayed {
        return fb("graphql: UpdateDiscussionTopic unlock date");
    }
    // `sync_attachment_with_publish_state` relocks a kept file on a state change
    if (topic.workflow_state == "post_delayed") != post_delayed && kept_file.is_some() {
        return fb("graphql: UpdateDiscussionTopic kept attachment state change");
    }
    // outside test mode `clear_stream_items` is a job that also clears Redis
    if topic.is_announcement() && post_delayed && !req.call.ctx.app.test_mode {
        return fb("graphql: UpdateDiscussionTopic announcement stream clear job");
    }
    // an announcement update broadcasts only with `notify_users` (its state stays
    // active); `validates :message, presence: true`
    if topic.is_announcement() && message.as_deref().is_none_or(|m| m.trim().is_empty()) {
        return fb("graphql: UpdateDiscussionTopic announcement message");
    }
    let ann_broadcast = if topic.is_announcement() && notify_users {
        if post_delayed || admins_only {
            return fb("graphql: UpdateDiscussionTopic announcement visibility");
        }
        crate::notifications::plan_announcement(
            pool,
            &crate::notifications::AnnouncementFacts {
                course_id: course.id,
                root_account_id: topic.root_account_id,
                author: topic.user_id,
                locked: false,
                section_specific: false,
                message: message.as_deref(),
            },
        )
        .await?
    } else {
        None
    };

    // a11y scan job (same guard as create)
    if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        if env.feature_enabled(&sa_target, "a11y_checker_additional_resources").await.unwrap_or(false) {
            return fb("graphql: UpdateDiscussionTopic a11y scan");
        }
    }

    let removing = graded_input.is_some_and(|i| matches!(i.get("setAssignment"), Some(Value::Bool(false))));
    let graded_remove = match (graded_input, topic.assignment_id) {
        (Some(input), Some(asg_id)) if removing => {
            Some(super::ops_w12_writes::plan_graded_remove(&req.call, input, asg_id, topic.id).await?)
        }
        _ => None,
    };
    // `update_ungraded_discussion` (ungraded course topics, or a graded topic
    // being ungraded here; validate before any write)
    let (ungraded_before, deferred_ungraded) = match &ungraded_overrides {
        Some(list) if topic.assignment_id.is_none() && graded_input.is_none() => (
            Some(super::ops_w12_writes::apply_ungraded_overrides(req, course.id, topic.id, list).await?),
            None,
        ),
        Some(list) if graded_remove.is_some() => {
            if !canvas_db::assignment_versions::topic_override_stamps(pool, topic.id)
                .await
                .map_err(db_err)?
                .is_empty()
            {
                return fb("graphql: UpdateDiscussionTopic overrides");
            }
            super::ops_w12_writes::check_create_ungraded_overrides(req, course.id, list, unlock_at, lock_at).await.map_err(Fallback::after_write)?;
            (None, Some(list.as_slice()))
        }
        Some(_) => return fb("graphql: UpdateDiscussionTopic overrides"),
        None => (None, None),
    };
    // write-safety-reset: the ungraded overrides above apply only without
    // graded_input, and every graded path below needs it
    let graded = match (graded_input, topic.assignment_id) {
        (Some(input), Some(asg_id)) if !removing => {
            let plan = super::ops_w12_writes::plan_graded_topic(
                req,
                input,
                asg_id,
                &title,
                message.as_deref(),
                update_checkpoints.is_some(),
                delete_checkpoints,
                final_group_category,
            )
            .await?;
            if delete_checkpoints {
                // "Checkpoints cannot be disabled after replies have been made."
                if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                    return fb("graphql: UpdateDiscussionTopic checkpoints with replies");
                }
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course.id).await?;
            }
            if let Some(list) = &update_checkpoints {
                if input.get("postToSis") == Some(&Value::Bool(true)) {
                    return fb("graphql: UpdateDiscussionTopic checkpoints validation");
                }
                let parent_only_visible = input.get("onlyVisibleToOverrides") == Some(&Value::Bool(true));
                if list.iter().any(|c| c.only_visible != parent_only_visible) {
                    return fb("graphql: UpdateDiscussionTopic checkpoint visibility");
                }
                if plan.converting {
                    // "Checkpoints cannot be enabled after replies have been made."
                    if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                        return fb("graphql: UpdateDiscussionTopic checkpoints with replies");
                    }
                    crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course.id).await?;
                    crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, course.id, list).await?;
                } else {
                    crate::routes::assignments::checkpoints::check_checkpoint_update_supported(
                        pool,
                        course.id,
                        asg_id,
                        list,
                        req.call.ctx.app.test_mode,
                    )
                    .await?;
                }
            }
            // the topic takes the assignment's `lock_at` / `unlock_at`
            if plan.lock_at != lock_at || plan.unlock_at != unlock_at {
                return fb("graphql: UpdateDiscussionTopic assignment dates differ");
            }
            let acct = Target::account(&env, course.account_id)
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            let api = super::ops_w12_writes::run_graded_update(req, &plan, topic.id).await?;
            Some((plan, api, checkpoints))
        }
        _ => None,
    };

    // write-safety-reset: creating an assignment excludes the graded update above
    let graded_create = match graded_input {
        Some(input) if creating_assignment => {
            let for_checkpoints = update_checkpoints.is_some();
            if post_delayed || guards.old_assignment_id.is_some() {
                return fb("graphql: UpdateDiscussionTopic create assignment state");
            }
            if let Some(list) = &update_checkpoints {
                if input.get("postToSis") == Some(&Value::Bool(true))
                    || gw12::course_restricts_quantitative_data(pool, course.id).await.map_err(db_err)?
                {
                    return fb("graphql: UpdateDiscussionTopic checkpoints validation");
                }
                if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                    return fb("graphql: UpdateDiscussionTopic checkpoints with replies");
                }
                let parent_only_visible = input.get("onlyVisibleToOverrides") == Some(&Value::Bool(true));
                if list.iter().any(|c| c.only_visible != parent_only_visible) {
                    return fb("graphql: UpdateDiscussionTopic checkpoint visibility");
                }
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course.id).await?;
                crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, course.id, list).await?;
            }
            // `CreateAssignment` takes the topic's course and title
            let mut create_input = input.clone();
            create_input.remove("setAssignment");
            create_input.insert("courseId".into(), Value::String(course.id.to_string()));
            create_input.insert("name".into(), Value::String(title.clone()));
            let (params, a_lock, a_unlock) =
                super::ops_w12_writes::plan_graded_create(&create_input, course.id, true, for_checkpoints)?;
            if a_lock != lock_at || a_unlock != unlock_at {
                return fb("graphql: UpdateDiscussionTopic assignment dates differ");
            }
            let acct = Target::account(&env, course.account_id)
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            let api = super::ops_w12_writes::run_graded_create(req, params, course.id, message.clone(), for_checkpoints).await?;
            let asg_id = api
                .get("id")
                .and_then(Value::as_i64)
                .ok_or(Fallback::AFTER_WRITE)?;
            Some((asg_id, api, checkpoints))
        }
        _ => None,
    };

    let content_changed = message != topic.message || Some(&title) != topic.title.as_ref();
    let edited_at = if content_changed { Some(now) } else { topic.edited_at };

    gw12::update_topic(
        pool,
        &gw12::TopicUpdate {
            id: topic.id,
            title: &title,
            message: message.as_deref(),
            discussion_type: &discussion_type,
            require_initial_post,
            allow_rating,
            only_graders_can_rate,
            podcast_enabled,
            podcast_has_student_posts,
            expanded,
            expanded_locked,
            sort_order: &sort_order,
            sort_order_locked,
            todo_date,
            delayed_post_at: if vars.contains_key("delayedPostAt") { delayed_post_at } else { topic.delayed_post_at },
            unlock_at,
            lock_at,
            locked: false,
            workflow_state: if unpublished {
                "unpublished"
            } else if post_delayed {
                "post_delayed"
            } else {
                "active"
            },
            last_reply_at,
            edited_at,
            editor_id: req.user_id,
            now,
        },
        course.id,
    )
    .await
    .map_err(db_err)?;
    if let Some((asg_id, _, _)) = &graded_create {
        gw12::link_topic_assignment(pool, topic.id, *asg_id).await.map_err(db_err)?;
    }

    // `should_clear_all_stream_items?`: an announcement that isn't available yet
    // after a date change (here: active to post_delayed)
    if topic.is_announcement() && post_delayed {
        canvas_db::discussions_store::delete_topic_stream_items(pool, topic.id).await.map_err(db_err)?;
    }
    if delayed_changed {
        if let Some(run_at) = delayed_post_at {
            enqueue_delayed_post_job(pool, topic.is_announcement(), topic.id, run_at, now).await?;
        }
    }
    if let Some(att) = &new_file {
        // `sync_attachment_with_publish_state`: locked while the topic isn't available
        gw12::attach_topic_file(pool, topic.id, att.id, not_yet || admins_only, now).await.map_err(db_err)?;
    } else if remove_attachment && topic.attachment_id.is_some() {
        gw12::detach_topic_file(pool, topic.id).await.map_err(db_err)?;
    }
    if let Some(groups) = &sub_groups {
        gw12::set_topic_group_category(pool, topic.id, final_group_category).await.map_err(db_err)?;
        refresh_subtopics(pool, topic.id, final_group_category, groups, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    // `update_associated_content_tags`: module items follow the title
    if guards.has_content_tags && Some(&title) != topic.title.as_ref() {
        canvas_db::assignments_store::sync_content_tags(pool, "DiscussionTopic", topic.id, &title, "active", now)
            .await
            .map_err(db_err)?;
    }

    // `on_update_send_to_streams`: content changes regenerate the stream item.
    let fresh = gdisc::find_topic(pool, topic.id)
        .await
        .map_err(db_err)?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    // `should_send_to_stream`: not before its date, and not unpublished
    if content_changed && !not_yet && !unpublished {
        let recips = if admins_only {
            gw12::active_course_admin_ids(pool, course.id, now).await.map_err(db_err)?
        } else {
            gw7::active_course_participant_ids(pool, course.id, now).await.map_err(db_err)?
        };
        if !recips.is_empty() {
            if let Some(extra) = gw7::stream_topic_extra(pool, topic.id).await.map_err(db_err)? {
                let (total_root, latest) = gw7::latest_root_entries_for_stream(pool, topic.id, 3)
                    .await
                    .map_err(db_err)?;
                // With a `groupCategoryId` key the mutation saves once before
                // setting `editor`; that first save regenerates the stream item.
                let mut streamed = fresh.clone();
                if vars.contains_key("groupCategoryId") {
                    streamed.editor_id = topic.editor_id;
                }
                let short_name = gw12::course_short_name(pool, course.id).await.map_err(db_err)?;
                let yaml = build_topic_stream_item_yaml_ext(
                    &streamed,
                    &extra,
                    total_root,
                    &latest,
                    short_name.as_deref().unwrap_or(""),
                    None,
                    new_file.as_ref().or(kept_file.as_ref()).map(|a| (a.id, a.display_name.as_deref())),
                    crate::routes::graphql::StreamTimes::Plain,
                );
                let read_states = gw7::topic_participant_read_states(pool, topic.id, &recips)
                    .await
                    .map_err(db_err)?;
                gw7::upsert_discussion_topic_stream_item(
                    pool, topic.id, "Course", course.id, &yaml, &recips, &read_states, now,
                )
                .await
                .map_err(db_err)?;
            }
        }
    }

    if let Some(b) = ann_broadcast {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, fresh.id, fresh.title.as_deref().unwrap_or(""), fresh.message.as_deref(), now).await?;
    }

    let mut dt = Map::new();
    dt.insert("_id".into(), Value::String(fresh.id.to_string()));
    dt.insert("contextType".into(), Value::String("Course".into()));
    dt.insert("title".into(), json!(fresh.title));
    dt.insert("message".into(), json!(fresh.message));
    dt.insert("published".into(), Value::Bool(fresh.workflow_state != "unpublished"));
    dt.insert("requireInitialPost".into(), Value::Bool(fresh.require_initial_post));
    dt.insert("anonymousState".into(), json!(fresh.anonymous_state));
    dt.insert("delayedPostAt".into(), opt_iso8601_utc(fresh.unlock_at.or(fresh.delayed_post_at)));
    dt.insert("lockAt".into(), opt_iso8601_utc(fresh.lock_at));
    dt.insert("discussionType".into(), json!(fresh.discussion_type));
    dt.insert("isAnonymousAuthor".into(), Value::Bool(fresh.is_anonymous_author));
    dt.insert("allowRating".into(), Value::Bool(fresh.allow_rating));
    dt.insert("onlyGradersCanRate".into(), Value::Bool(fresh.only_graders_can_rate));
    dt.insert("onlyVisibleToOverrides".into(), Value::Bool(fresh.only_visible_to_overrides));
    dt.insert("todoDate".into(), opt_iso8601_utc(fresh.todo_date));
    dt.insert("podcastEnabled".into(), Value::Bool(fresh.podcast_enabled));
    dt.insert("podcastHasStudentPosts".into(), Value::Bool(fresh.podcast_has_student_posts));
    dt.insert("isAnnouncement".into(), Value::Bool(fresh.is_announcement()));
    dt.insert("replyToEntryRequiredCount".into(), json!(fresh.reply_to_entry_required_count));
    dt.insert("expanded".into(), Value::Bool(fresh.expanded));
    dt.insert("expandedLocked".into(), Value::Bool(fresh.expanded_locked));
    dt.insert("sortOrder".into(), Value::String(fresh.sort_order.clone()));
    dt.insert("sortOrderLocked".into(), Value::Bool(fresh.sort_order_locked));
    let attachment_json = match &new_file {
        Some(att) => {
            let root = Target::account(&env, req.call.ctx.domain_root_account.id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let no_verifier = env.feature_enabled(&root, "disable_adding_uuid_verifier_in_api").await.unwrap_or(false);
            edit_v2_attachment_json(req, att, true, not_yet || admins_only, no_verifier, true, now).await?
        }
        None => match &kept_file {
            Some(att) => {
                let root = Target::account(&env, req.call.ctx.domain_root_account.id)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let no_verifier = env.feature_enabled(&root, "disable_adding_uuid_verifier_in_api").await.unwrap_or(false);
                edit_v2_attachment_json(req, att, true, false, no_verifier, true, now).await?
            }
            None => Value::Null,
        },
    };
    dt.insert("attachment".into(), attachment_json);
    if let Some(before) = &ungraded_before {
        super::ops_w12_writes::version_ungraded_overrides(req, topic.id, before, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(plan) = &graded_remove {
        super::ops_w12_writes::finish_graded_remove(&req.call, plan, topic.id, topic.root_account_id, &title, message.as_deref(), true, now)
            .await?;
        if plan.checkpointed {
            dt.insert("replyToEntryRequiredCount".into(), json!(0));
        }
        if let Some(list) = deferred_ungraded {
            super::ops_w12_writes::apply_ungraded_overrides(req, course.id, topic.id, list).await.map_err(Fallback::after_write)?;
        }
    }
    if let (Some(list), Some((plan, _, _))) = (&update_checkpoints, &graded) {
        let mut required = fresh.reply_to_entry_required_count;
        let mut changed_override_cps = Vec::new();
        let mut any_destroyed = false;
        let mut aggregate_points = plan.converting;
        for c in list {
            if plan.converting {
                crate::routes::assignments::checkpoints::create_discussion_checkpoint(
                    &req.call,
                    course.id,
                    topic.root_account_id,
                    plan.assignment.id,
                    topic.id,
                    required,
                    c,
                    now,
                )
                .await.map_err(Fallback::after_write)?;
            } else {
                let res = crate::routes::assignments::checkpoints::update_discussion_checkpoint(
                    &req.call,
                    course.id,
                    topic.root_account_id,
                    plan.assignment.id,
                    topic.id,
                    required,
                    c,
                    now,
                )
                .await.map_err(Fallback::after_write)?;
                if res.overrides_changed {
                    changed_override_cps.push(res.checkpoint_id);
                }
                any_destroyed |= res.override_destroyed;
                if res.points_changed && !any_destroyed {
                    aggregate_points = true;
                }
            }
            if c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY {
                required = c.replies_required;
            }
        }
        crate::routes::assignments::checkpoints::finish_checkpoint_overrides_slm(
            &req.call,
            course.id,
            topic.root_account_id,
            plan.assignment.id,
            &changed_override_cps,
            now,
        )
        .await.map_err(Fallback::after_write)?;
        if aggregate_points {
            canvas_db::checkpoint_writes::aggregate_checkpoint_parent(pool, plan.assignment.id).await.map_err(db_err)?;
        }
        dt.insert("replyToEntryRequiredCount".into(), json!(required));
    }
    if let (Some(list), Some((asg_id, _, _))) = (&update_checkpoints, &graded_create) {
        let mut required = fresh.reply_to_entry_required_count;
        for c in list {
            crate::routes::assignments::checkpoints::create_discussion_checkpoint(
                &req.call,
                course.id,
                topic.root_account_id,
                *asg_id,
                topic.id,
                required,
                c,
                now,
            )
            .await.map_err(Fallback::after_write)?;
            if c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY {
                required = c.replies_required;
            }
        }
        canvas_db::checkpoint_writes::aggregate_checkpoint_parent(pool, *asg_id).await.map_err(db_err)?;
        dt.insert("replyToEntryRequiredCount".into(), json!(required));
    }
    if let (true, Some((plan, _, _))) = (delete_checkpoints, &graded) {
        crate::routes::assignments::checkpoints::delete_discussion_checkpoints(
            &req.call,
            course.id,
            topic.root_account_id,
            plan.assignment.id,
            topic.id,
            // `setCheckpoints: false` after `UpdateAssignment`'s save
            &["only_visible_to_overrides", "due_at"],
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        dt.insert("replyToEntryRequiredCount".into(), json!(0));
    }
    // the checkpoint services' topic saves refresh the children again
    if let (Some(groups), true) = (&sub_groups, update_checkpoints.is_some() || delete_checkpoints || graded_remove.as_ref().is_some_and(|p| p.checkpointed)) {
        refresh_subtopics(pool, topic.id, final_group_category, groups, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    let assignment_json = match (&graded, &graded_remove) {
        _ if graded_create.is_some() => {
            let (asg_id, api, checkpoints) = graded_create.as_ref().unwrap();
            super::ops_w12_writes::graded_topic_assignment_json(
                req,
                *asg_id,
                api,
                *checkpoints,
                false,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?
        }
        (Some((plan, api, checkpoints)), _) => super::ops_w12_writes::graded_topic_assignment_json(
            req,
            plan.assignment.id,
            api,
            *checkpoints,
            false,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?,
        (None, Some(plan)) => {
            let acct = Target::account(&env, course.account_id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            super::ops_w12_writes::removed_assignment_json(req, plan, checkpoints).await.map_err(crate::api::Fallback::after_write)?
        }
        (None, None) => Value::Null,
    };
    let mut assignment_json = assignment_json;
    // a conversion's creator service clears the parent's due date after the update
    if let (Some((plan, _, _)), Value::Object(m)) = (&graded, &mut assignment_json) {
        if plan.converting {
            m.insert("dueAt".into(), Value::Null);
        }
    }
    dt.insert("assignment".into(), assignment_json);
    dt.insert("__typename".into(), Value::String("Discussion".into()));
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(dt));
    payload.insert("errors".into(), Value::Null);
    payload.insert("__typename".into(), Value::String("UpdateDiscussionTopicPayload".into()));
    let mut data = Map::new();
    data.insert("updateDiscussionTopic".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `EditV2Attachment` on the topic payload: the file's download url (none when
/// it's locked for a viewer who doesn't manage the file) and its usage rights.
async fn edit_v2_attachment_json(
    req: &GqlRequest,
    att: &gdisc::AttachmentFullRow,
    is_att_admin: bool,
    sync_attachment_locked: bool,
    disable_uuid_verifier: bool,
    apollo: bool,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let blocked = !is_att_admin
        && (sync_attachment_locked
            || att.locked
            || att.unlock_at.is_some_and(|u| u > now)
            || att.lock_at.is_some_and(|l| l < now));
    let url = if blocked {
        Value::Null
    } else {
        let mut params = vec![("download_frd", "1".to_string())];
        if !disable_uuid_verifier {
            if let Some(uuid) = att.uuid.as_deref() {
                params.push(("verifier", uuid.to_string()));
            }
        }
        params.sort_by(|a, b| a.0.cmp(b.0));
        let qs = params
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        Value::String(format!("{}/files/{}/download?{qs}", req.call.origin, att.id))
    };
    let ur_val = if let Some(ur_id) = att.usage_rights_id {
        let urs = gdisc::usage_rights_by_ids(pool, &[ur_id])
            .await
            .map_err(db_err)?;
        match urs.get(&ur_id) {
            Some(ur) => {
                let mut urm = Map::new();
                urm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("UsageRights", ur.id)),
                );
                urm.insert(
                    "legalCopyright".into(),
                    ur.legal_copyright
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                urm.insert(
                    "license".into(),
                    ur.license
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                urm.insert(
                    "useJustification".into(),
                    ur.use_justification
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                urm.insert("_id".into(), Value::String(ur.id.to_string()));
                typename(&mut urm, apollo, "UsageRights");
                Value::Object(urm)
            }
            None => Value::Null,
        }
    } else {
        Value::Null
    };
    let mut am = Map::new();
    am.insert("id".into(), Value::String(encode_relay_id("File", att.id)));
    am.insert("_id".into(), Value::String(att.id.to_string()));
    am.insert(
        "displayName".into(),
        att.display_name
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    am.insert("url".into(), url);
    am.insert("usageRights".into(), ur_val);
    typename(&mut am, apollo, "File");
    Ok(Value::Object(am))
}

/// `CanvasTextHelper.truncate_text(text, max_length:)`: cut to fit with "...".
fn truncate_text(text: &str, max_length: usize) -> String {
    if text.chars().count() <= max_length {
        return text.to_string();
    }
    let keep: String = text.chars().take(max_length.saturating_sub(3)).collect();
    format!("{keep}...")
}

/// `DiscussionTopic#refresh_subtopics` after a save: each group's child topic
/// takes the root's copied attributes (created when missing), and the rest
/// are deleted.
async fn refresh_subtopics(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    group_category_id: Option<i64>,
    groups: &[(i64, String)],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut kept = Vec::new();
    if let Some(gc) = group_category_id {
        let root = gdisc::find_topic(pool, topic_id).await.map_err(db_err)?.ok_or(Fallback("graphql: refresh_subtopics root"))?;
        let title = root.title.clone().unwrap_or_default();
        let discussion_type = root.discussion_type.clone().unwrap_or_else(|| "threaded".into());
        // a topic without an author (made from its assignment) saves with its editor's
        let author = root.user_id.or(root.editor_id);
        for (gid, gname) in groups {
            let child_title = truncate_text(&format!("{title} - {gname}"), 250);
            let sync = gw12::ChildTopicSync {
                title: &child_title,
                message: root.message.as_deref(),
                reply_to_entry_required_count: root.reply_to_entry_required_count,
                assignment_id: root.assignment_id,
                attachment_id: root.attachment_id,
                group_category_id: gc,
                user_id: author,
                discussion_type: &discussion_type,
                workflow_state: &root.workflow_state,
                allow_rating: root.allow_rating,
                only_graders_can_rate: root.only_graders_can_rate,
                sort_by_rating: root.sort_by_rating,
                sort_order: &root.sort_order,
                sort_order_locked: root.sort_order_locked,
                expanded: root.expanded,
                expanded_locked: root.expanded_locked,
            };
            let child = match gw12::child_topic_id(pool, topic_id, *gid).await.map_err(db_err)? {
                Some(id) => {
                    gw12::sync_child_topic(pool, id, &sync, now).await.map_err(db_err)?;
                    (id, false)
                }
                None => gw10::insert_gql_discussion_topic(
                    pool,
                    &gw10::CreateGqlTopicInput {
                        context_type: "Group",
                        context_id: *gid,
                        root_account_id: root.root_account_id,
                        user_id: author.unwrap_or(0),
                        is_announcement: false,
                        title: &child_title,
                        message: root.message.as_deref(),
                        workflow_state: &root.workflow_state,
                        discussion_type: &discussion_type,
                        delayed_post_at: None,
                        lock_at: None,
                        todo_date: None,
                        attachment_id: root.attachment_id,
                        sync_attachment_locked: false,
                        podcast_enabled: false,
                        podcast_has_student_posts: false,
                        require_initial_post: false,
                        locked: false,
                        allow_rating: root.allow_rating,
                        only_graders_can_rate: root.only_graders_can_rate,
                        only_visible_to_overrides: false,
                        sort_order: &root.sort_order,
                        sort_order_locked: root.sort_order_locked,
                        expanded: root.expanded,
                        expanded_locked: root.expanded_locked,
                        anonymous_state: None,
                        is_anonymous_author: false,
                        is_section_specific: false,
                        section_ids: &[],
                        author_subscribed: false,
                        announcement_participant_ids: &[],
                        assignment_id: root.assignment_id,
                        group_category_id: Some(gc),
                        root_topic_id: Some(topic_id),
                        subtopics_refreshed: true,
                        now,
                    },
                )
                .await
                .map_err(db_err)
                .map(|id| (id, true))?,
            };
            if child.1 && root.reply_to_entry_required_count > 0 {
                canvas_db::checkpoint_writes::set_reply_to_entry_required_count(pool, child.0, root.reply_to_entry_required_count, now)
                    .await
                    .map_err(db_err)?;
            }
            kept.push(child.0);
        }
    }
    gw12::copy_topic_attachment_associations(pool, topic_id, &kept, now).await.map_err(db_err)?;
    gw12::delete_other_child_topics(pool, topic_id, &kept).await.map_err(db_err)?;
    Ok(())
}
