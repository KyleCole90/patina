//! Wave 10 GraphQL operations owned by the graphql worker.
//!
//! 1. `CreateDiscussionTopic` (edit_v2 + educator widget dashboard variants)

pub use canvas_web_core::routes::graphql::ops_wave10::*;
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::dashboard_rows as ddb;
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
use super::helpers::{data_response, date_time_input, encode_relay_id, root_field_error, var_id};
use super::variables::required_variable;
use super::ops_discussions::{resolve_topic_context, view_entries};
use super::ops_wave7::build_topic_stream_item_yaml_ext;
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

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    let dh = req.doc_hash;
    match req.op_name {
        "UpdateDiscussionTopic" if dh == update_topic_hash() => Some(resolver!(update_discussion_topic)),
        "CreateDiscussionTopic" => {
            if dh == h.create_topic_plain {
                Some(resolver!(create_discussion_topic, false, false))
            } else if dh == h.create_topic_apollo {
                Some(resolver!(create_discussion_topic, true, false))
            } else if dh == h.create_topic_widget_plain {
                Some(resolver!(create_discussion_topic, false, true))
            } else if dh == h.create_topic_widget_apollo {
                Some(resolver!(create_discussion_topic, true, true))
            } else {
                None
            }
        }
        "GetEducatorCourses" => {
            if dh == h.educator_courses_plain {
                Some(resolver!(get_educator_courses, false))
            } else if dh == h.educator_courses_apollo {
                Some(resolver!(get_educator_courses, true))
            } else {
                None
            }
        }
        "UpdateDiscussionEntry" => {
            if dh == h.update_entry_plain {
                Some(resolver!(update_discussion_entry_op, false))
            } else if dh == h.update_entry_apollo {
                Some(resolver!(update_discussion_entry_op, true))
            } else {
                None
            }
        }
        "DeleteDiscussionEntry" => {
            if dh == h.delete_entry_plain {
                Some(resolver!(delete_discussion_entry_op, false))
            } else if dh == h.delete_entry_apollo {
                Some(resolver!(delete_discussion_entry_op, true))
            } else {
                None
            }
        }
        "RestoreDeletedDiscussionEntry" => {
            if dh == h.restore_entry_plain {
                Some(resolver!(restore_deleted_discussion_entry_op, false))
            } else if dh == h.restore_entry_apollo {
                Some(resolver!(restore_deleted_discussion_entry_op, true))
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
    // a `Boolean`, already coerced
    Ok(vars.get(key).and_then(Value::as_bool))
}

fn opt_str_map<'a>(vars: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, Fallback> {
    // a `String` or an enum, already coerced
    Ok(vars.get(key).and_then(Value::as_str))
}

/// `CanvasTime.fancy_midnight` for a time held in `zone`: local midnight
/// becomes `end_of_day` (the column keeps its microseconds).
fn fancy_midnight_in(zone: &crate::routes::calendar::tz::CalTz, t: NaiveDateTime) -> NaiveDateTime {
    let local = zone.utc_to_local(t);
    if local.hour() == 0 && local.minute() == 0 && local.second() == 0 && local.nanosecond() == 0 {
        zone.local_to_utc(local.date().and_hms_micro_opt(23, 59, 59, 999_999).unwrap_or(local))
    } else {
        t
    }
}

/// `context.time_zone`: the course's zone, else its root account's default.
async fn course_zone(
    pool: &canvas_db::PgPool,
    course: Option<&gdisc::CourseMetaRow>,
    root_account_id: i64,
) -> Result<crate::routes::calendar::tz::CalTz, Fallback> {
    if let Some(z) = course.and_then(|c| c.time_zone.as_deref()).and_then(crate::time_parse::known_zone) {
        return Ok(z);
    }
    Ok(crate::time_parse::account_zone(
        gdisc::root_account_default_time_zone(pool, root_account_id).await.map_err(db_err)?.as_deref(),
    ))
}

fn create_topic_field_error(req: &GqlRequest, apollo: bool, attr: &str, msg: &str) -> Outcome {
    create_topic_errors(req, apollo, Some(attr), &[msg])
}

fn create_topic_errors(req: &GqlRequest, apollo: bool, attr: Option<&str>, messages: &[&str]) -> Outcome {
    let errors = messages.iter().map(|msg| {
        let mut err = Map::new();
        err.insert("attribute".into(), json!(attr));
        err.insert("message".into(), json!(msg));
        typename(&mut err, apollo, "ValidationError");
        Value::Object(err)
    }).collect();
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(errors));
    typename(&mut payload, apollo, "CreateDiscussionTopicPayload");
    let mut data = Map::new();
    data.insert("createDiscussionTopic".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

const CHECKPOINT_POINTS_ERROR: &str = "The value of possible points for this assignment cannot exceed 999999999.";

/// AssignmentBase#validate_for_checkpoints runs on both direct creates
/// and conversions to a newly graded topic, including explicit nulls.
fn checkpoint_parent_error(input: &Map<String, Value>) -> Option<String> {
    for (key, name) in [
        ("pointsPossible", "points_possible"),
        ("dueAt", "due_at"),
        ("lockAt", "lock_at"),
        ("unlockAt", "unlock_at"),
    ] {
        if input.contains_key(key) {
            return Some(format!("Cannot set {name} in the parent assignment for checkpoints."));
        }
    }
    (!super::helpers::list_items(input.get("assignmentOverrides")).is_empty())
        .then(|| "Assignment overrides are not allowed in the parent assignment for checkpoints.".into())
}

fn excessive_checkpoint_points(checkpoints: &[Value]) -> bool {
    // DiscussionTopicsHelper sums each checkpoint's integer part.
    checkpoints.iter().filter_map(|c| c.get("pointsPossible")?.as_f64()).map(f64::trunc).sum::<f64>() >= 1_000_000_000.0
}

fn create_topic_validation_error(req: &GqlRequest, apollo: bool, msg: &str) -> Outcome {
    create_topic_field_error(req, apollo, "message", msg)
}

/// The nested assignment mutations return ActiveModel errors as
/// [attribute, message] pairs. The create mutation passes the whole list
/// to validation_error; the update mutation returns the pairs directly.
fn assignment_result(
    req: &GqlRequest,
    response: super::ops_w12_inbox::RestResult,
    creating_topic: Option<bool>,
    updating_assignment: bool,
    validation: &mut Option<Outcome>,
) -> Result<Value, Outcome> {
    use super::ops_w12_inbox::RestResult;
    let body = match response {
        RestResult::Ok(value) => return Ok(value),
        RestResult::Err { body, .. } => body,
    };
    let mut pairs = Vec::new();
    if let Some(errors) = body["errors"].as_object() {
        for (key, items) in errors {
            // The REST controller additionally wraps the validation in
            // invalid_record, absent from assignment.errors.entries.
            if key == "invalid_record" && !updating_assignment {
                continue;
            }
            for item in super::helpers::list_items(Some(items)) {
                if let Some(message) = item.get("message").and_then(Value::as_str).or_else(|| item.as_str()) {
                    pairs.push((item.get("attribute").and_then(Value::as_str).unwrap_or(key), message));
                }
            }
        }
    } else if let Some(errors) = body["errors"].as_array() {
        for error in errors {
            if let Some(message) = error["message"].as_str().or_else(|| error.as_str()) {
                pairs.push((error["attribute"].as_str().unwrap_or("base"), message));
            }
        }
    }
    if pairs.is_empty() {
        if let Some(message) = body["message"].as_str().or_else(|| body["errors"].as_str()) {
            pairs.push(("base", message));
        } else {
            return Err(Err(Fallback::after_write(body.clone())));
        }
    }
    let error = if let Some(apollo) = creating_topic {
        let inspected = pairs.iter().map(|(attr, message)| {
            format!("[:{attr}, {}]", crate::api::raised::ruby_inspect_str(message))
        }).collect::<Vec<_>>().join(", ");
        create_topic_validation_error(req, apollo, &format!("[{inspected}]"))
    } else {
        update_topic_errors(req, &pairs)
    };
    // A failed override batch can have a saved parent. Finish the
    // corresponding topic save before returning the validation payload.
    if let Some(id) = body["id"].as_i64() {
        *validation = Some(error);
        Ok(json!({"id": id}))
    } else {
        Err(error)
    }
}

fn update_topic_field_error(req: &GqlRequest, attr: &str, msg: &str) -> Outcome {
    update_topic_errors(req, &[(attr, msg)])
}

pub(super) fn update_topic_errors(req: &GqlRequest, errors: &[(&str, &str)]) -> Outcome {
    let errors = errors.iter().map(|(attribute, message)| {
        json!({"attribute": attribute, "message": message, "__typename": "ValidationError"})
    }).collect();
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(errors));
    payload.insert("__typename".into(), Value::String("UpdateDiscussionTopicPayload".into()));
    let mut data = Map::new();
    data.insert("updateDiscussionTopic".into(), Value::Object(payload));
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
        .ok_or(Fallback::NOT_FOUND)?;
    let mut pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(row.preferences.as_deref())?;
    let key = "create_announcements_unlocked";
    let new_val = YVal::Bool(unlocked);
    match pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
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

/// The prepare proc returns a GraphQL::ExecutionError object for a
/// wrong-type Relay id. Unlike a direct `find`, the discussion mutation
/// calls a method on that value first (find_context or process_common_inputs).
fn topic_prepared_id(req: &GqlRequest, raw: &str, kind: &str, field: &str) -> Result<i64, Outcome> {
    let Some(id) = super::helpers::prepared_root_id(req, raw, kind, field)? else {
        let method = if kind == "Context" { "=~" } else { "to_i" };
        return Err(Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method '{method}' for an instance of GraphQL::ExecutionError"),
        )));
    };
    Ok(crate::api::find::find_id(&id).map_err(Err)?.unwrap_or(crate::api::find::NO_ROW))
}

async fn topic_groups(
    pool: &canvas_db::PgPool,
    category: i64,
) -> Result<Vec<(i64, String)>, Fallback> {
    if let Some(constraint) = gw12::missing_topic_group_constraint(pool, category).await.map_err(db_err)? {
        let detail = format!(
            "ERROR:  insert or update on table \"discussion_topics\" violates foreign key constraint \"{constraint}\"\n\
             DETAIL:  Key (group_category_id)=({category}) is not present in table \"group_categories\".\n"
        );
        return Err(Fallback::raised(
            "ActiveRecord::InvalidForeignKey",
            format!("PG::ForeignKeyViolation: {detail} caused by {detail}"),
        ));
    }
    gw12::topic_category_groups(pool, category).await.map_err(db_err)
}

async fn create_discussion_topic(req: &GqlRequest, apollo: bool, widget: bool) -> Outcome {
    let vars: &Map<String, Value> = if widget {
        match req.variables.get("input") {
            Some(Value::Object(m)) => m,
            _ => return required_variable(req, "input"),
        }
    } else {
        &req.variables
    };

    // Unsupported complex features fall back cleanly before any write.
    // A graded topic runs `CreateAssignment` with the topic as its submittable.
    // In Ruby `{}.present?` is false, so an empty `{}` assignment is a no-op.
    let graded_input = match vars.get("assignment") {
        Some(Value::Object(m)) if !m.is_empty() => Some(m),
        _ => None,
    };
    // checkpoints: two dated checkpoints on a new graded topic
    let checkpoints = super::helpers::list_items(vars.get("checkpoints"));
    // a group discussion: `refresh_subtopics` makes one child topic per group
    let group_category_id = var_id(vars, "groupCategoryId").and_then(|raw| super::ops_wave7::ruby_integer_cast(&raw));
    // `update_ungraded_discussion` returns early when `assignment.present?`.
    let overrides = super::helpers::list_items(vars.get("ungradedDiscussionOverrides"));
    let create_overrides: Option<Vec<Value>> = if overrides.is_empty() || graded_input.is_some() {
        None
    } else {
        Some(overrides.to_vec())
    };

    let Some(raw_context) = var_id(vars, "contextId") else {
        return required_variable(req, "contextId");
    };
    let context_id = match topic_prepared_id(req, &raw_context, "Context", "createDiscussionTopic") {
        Ok(id) => id,
        Err(out) => return out,
    };
    // `DiscussionTopicContextType!`: Course or Group
    let Some(context_type) = opt_str_map(vars, "contextType")? else {
        return required_variable(req, "contextType");
    };

    let is_announcement = opt_bool_map(vars, "isAnnouncement")?.unwrap_or(false);
    // Announcement isn't a supported assignment submission type. Submittable
    // detaches it, leaving an unpublished assignment and a deleted topic.
    let detached = is_announcement && graded_input.is_some();
    let group_category_id = group_category_id.filter(|_| !is_announcement);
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
        // `DiscussionTopicDiscussionType`: not_threaded, threaded, flat, side_comment
        Some(s) => s,
    };
    let sort_order = match opt_str_map(vars, "sortOrder")? {
        Some(s @ ("asc" | "desc" | "inherit")) => s,
        _ => "desc",
    };

    let delayed_post_at = date_time_input(vars.get("delayedPostAt"));
    let lock_at = date_time_input(vars.get("lockAt"));
    let todo_date = date_time_input(vars.get("todoDate"));

    let file_id = match var_id(vars, "fileId") {
        Some(raw) => match topic_prepared_id(req, &raw, "Attachment", "createDiscussionTopic") {
            Ok(id) => Some(id),
            Err(out) => return out,
        },
        None => None,
    };
    let raw_title = opt_str_map(vars, "title")?;
    let title_too_long = raw_title.is_some_and(|t| t.chars().count() > 255);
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
            return root_field_error(req, "createDiscussionTopic", "Not found");
        };
        let raid = c.root_account_id;
        (Some(c), None, raid)
    } else {
        let Some(g) = gdisc::find_group_context(pool, context_id)
            .await
            .map_err(db_err)?
        else {
            return root_field_error(req, "createDiscussionTopic", "Not found");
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
    let lock_at = match lock_at {
        Some(lock) => Some(fancy_midnight_in(&course_zone(pool, course_meta.as_ref(), root_account_id).await?, lock)),
        None => None,
    };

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
    coursework_facts::load_topic_draft(pool, &mut facts, group_ctx.as_ref().map(|g| g.id))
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
        can_create_assignment,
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
                delayed_post_at: delayed_post_at.map(Into::into),
                unlock_at: delayed_post_at.map(Into::into),
                lock_at: lock_at.map(Into::into),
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
                context_type == "Course" && p.grants(&facts.courses[&CourseId(context_id)], uid, "manage_assignments_add"),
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
    if anonymous_state.is_some() && (context_type == "Group" || group_category_id.is_some()) {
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
    if graded_input.is_some() && anonymous_state.is_some() {
        return create_topic_validation_error(
            req,
            apollo,
            "You are not able to create a graded anonymous discussion",
        );
    }

    if let Some(input) = graded_input {
        let raw = var_id(input, "courseId").unwrap_or_default();
        let id = match super::helpers::prepared_root_id(req, &raw, "Course", "createDiscussionTopic") {
            Ok(id) => id,
            Err(out) => return out,
        };
        // AssignmentCreate.courseId is parsed directly, outside the prepare proc.
        let Some(id) = id else {
            return Err(Fallback::raised("GraphQLHelpers::InvalidIDError", "expected an id for Course".into()));
        };
        if id != context_id.to_string() {
            return create_topic_validation_error(req, apollo, "Assignment context_id must match discussion topic context_id");
        }
    }

    if excessive_checkpoint_points(checkpoints) {
        return create_topic_validation_error(req, apollo, CHECKPOINT_POINTS_ERROR);
    }
    // 2. Authorization check (`verify_authorized_action!(discussion_topic, :create)`).
    if !can_create {
        // `verify_authorized_action!` raises before anything is saved.
        return root_field_error(req, "createDiscussionTopic", "not found");
    }

    let for_checkpoints = graded_input.is_some_and(|g| g.get("forCheckpoints") == Some(&Value::Bool(true)));
    let mut checkpoint_validation = None;
    let create_checkpoints = if graded_input.is_some() && checkpoints.len() == 2 {
        if !for_checkpoints {
            checkpoint_validation = Some("If checkpoints are defined, forCheckpoints: true must be provided to the discussion topic assignment.");
            None
        } else {
            match super::ops_w12_writes::parse_checkpoints(req, checkpoints, context_id, None, true).await {
                Ok(list) => Some(list),
                Err(response) => return response,
            }
        }
    } else {
        None
    };

    // 3. Announcement specific_sections handling.
    let section_ids = if is_announcement {
        match announcement_sections(req, specific_sections, context_id, context_type == "Course",
                                    has_read_roster, has_roster_admin, Some(apollo)).await {
            Ok(ids) => ids,
            Err(response) => return response,
        }
    } else {
        Vec::new()
    };
    let is_section_specific = !section_ids.is_empty();

    // 4. Expanded lock validation (`create_discussion_topic.rb:124-126`).
    if has_expanded && has_expanded_locked && !expanded && expanded_locked {
        return create_topic_validation_error(
            req,
            apollo,
            "Cannot set default thread state locked, when threads are collapsed",
        );
    }

    // 5. Message presence + sanitization (`Api::Html::Content.process_incoming` + `CanvasSanitize`).
    let uc_req = crate::user_content::Req::from(&req.call);
    let stored_message_owned: Option<String> = match raw_message {
        Some(m) if !m.trim().is_empty() => {
            let incoming = crate::user_content::process_incoming(&uc_req, m).await?;
            Some(crate::user_content::sanitize(&incoming)?)
        }
        _ => None,
    };
    let stored_message: Option<&str> = stored_message_owned.as_deref();
    let topic_associations = crate::user_content::plan_associations(
        &uc_req,
        stored_message,
        &crate::user_content::Owner {
            class: "DiscussionTopic",
            id: None,
            context: Some((context_type, context_id)),
            root_account_id: Some(root_account_id),
            concern: None,
        },
        Some(req.user_id),
    )
    .await?;

    // ActiveRecord validations on `discussion_topic.save!` (rescued as `errors_for`).
    // `save_lock_preferences` (`create_discussion_topic.rb:131`) runs before `save!`.
    if title_too_long
        || (expanded_locked && !expanded)
        || (is_announcement && stored_message.is_none_or(|m| m.trim().is_empty()))
    {
        if is_announcement {
            update_user_ann_lock_pref(req, !input_locked.unwrap_or(false), now).await?;
        }
        if title_too_long {
            return create_topic_field_error(
                req,
                apollo,
                "title",
                "is too long (maximum is 255 characters)",
            );
        }
        if expanded_locked && !expanded {
            return create_topic_field_error(
                req,
                apollo,
                "expandedLocked",
                "Cannot lock a collapsed discussion",
            );
        }
        return create_topic_field_error(req, apollo, "message", "can't be blank");
    }

    // 6. Attachment ownership + attach permission check.
    if let Some(fid) = file_id {
        // `Attachment.find` and the owner check raise `RecordNotFound`,
        // rescued as "Not found". `process_common_inputs` runs before CreateAssignment.
        let owner_id = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)?;
        if owner_id.flatten() != Some(req.user_id) {
            return root_field_error(req, "createDiscussionTopic", "Not found");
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
    let (account_announcement, account_topic) = if course_meta.is_none() && final_ws == "active" {
        crate::notifications::plan_account_group_notice(
            pool, context_id, req.user_id, stored_message, is_announcement, final_locked,
        ).await?
    } else {
        (None, None)
    };
    let ann_broadcast = if is_announcement && final_ws == "active" && !should_not_post_yet {
        if let Some(c) = &course_meta {
            crate::notifications::plan_context_announcement(
                pool,
                &crate::notifications::AnnouncementFacts {
                    course_id: c.id,
                    root_account_id,
                    author: Some(req.user_id),
                    locked: final_locked,
                    section_specific: is_section_specific,
                    message: stored_message,
                    admins_only: should_lock_yet && group_ctx.is_none(),
                },
                Some(&section_ids),
                group_ctx.as_ref().map(|g| g.id),
            )
            .await?
        } else {
            account_announcement
        }
    } else {
        None
    };
    // The create save broadcasts before update_ungraded_discussion adds
    // overrides. A group category also leaves the root topic in the course.
    let mut topic_broadcast = if is_announcement || final_ws != "active"
        || !gw7::has_any_notification(pool, &["New Discussion Topic"]).await.map_err(db_err)?
    {
        None
    } else if let Some(c) = &course_meta {
        if !canvas_db::notify_store::course_available(pool, c.id).await.map_err(db_err)? {
            None
        } else if let Some(group) = &group_ctx {
            crate::notifications::plan_new_group_topic(pool, group.id, c.id, root_account_id, Some(req.user_id), stored_message).await?
        } else {
            let scope = crate::notifications::TopicScope {
                sections: is_section_specific.then_some(section_ids.as_slice()),
                admins_only: should_lock_yet,
            };
            crate::notifications::plan_new_topic(pool, c.id, root_account_id, Some(req.user_id), stored_message, scope).await?
        }
    } else {
        account_topic
    };
    // `Announcement#create_observer_alerts_job` (after the save)
    let observer_alerts = is_announcement && context_type == "Course" && final_ws == "active";

    // 9. Compute stream & announcement participant recipients BEFORE writing.
    let effective_published = is_announcement || final_ws != "unpublished";
    let should_send_to_stream = effective_published && !should_not_post_yet;
    let mut stream_recips: Vec<i64> = Vec::new();
    let mut ann_part_ids: Vec<i64> = Vec::new();
    if should_send_to_stream {
        if context_type == "Course" {
            let c = course_meta.as_ref().unwrap();
            let course_unavail = c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now);
            let admins_only = course_unavail || should_lock_yet;
            // `visible_to_admins_only?`: only admins get the stream item
            let base = if admins_only {
                gw12::active_course_admin_ids(pool, c.id, now).await.map_err(db_err)?
            } else {
                gw7::active_course_participant_ids(pool, c.id, now).await.map_err(db_err)?
            };
            let visible = if is_section_specific && !admins_only {
                gw10::filter_users_with_section_visibility(pool, c.id, &section_ids, &base)
                    .await
                    .map_err(db_err)?
            } else {
                base
            };
            if is_announcement {
                ann_part_ids = if detached {
                    let mut participants = canvas_db::notify_store::course_participants_by_date(pool, c.id).await.map_err(db_err)?;
                    participants.retain(|id| visible.contains(id));
                    participants
                } else {
                    visible.clone()
                };
            }
            stream_recips = visible;
            if !admins_only && !stream_recips.contains(&req.user_id) {
                stream_recips.push(req.user_id);
            }
        } else {
            let g = group_ctx.as_ref().unwrap();
            stream_recips = gw7::active_group_participant_ids(
                pool,
                g.id,
                course_meta.as_ref().map(|c| c.id),
                now,
            )
            .await
            .map_err(db_err)?;
            if !stream_recips.contains(&req.user_id) {
                stream_recips.push(req.user_id);
            }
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
            return Err(Fallback::NOT_FOUND);
        };
        Some(att)
    } else {
        None
    };

    let sub_groups = match group_category_id {
        Some(gc) => Some(topic_groups(pool, gc).await?),
        None => None,
    };
    // `update_ungraded_discussion` after the save: no-op on Group/Announcement
    // (`discussion_base.rb:207`); checked now for Course topics.
    // CreateDiscussionTopic saves the topic before the separate override
    // transaction. A bad override leaves that topic and its callbacks intact.
    let mut override_validation = None;
    let create_overrides = if context_type == "Course" && !is_announcement {
        if let Some(list) = &create_overrides {
            override_validation = super::ops_w12_writes::check_create_ungraded_overrides(req, context_id, list).await?;
        }
        create_overrides
    } else {
        None
    };

    // Graded: `CreateAssignment` before the topic's writes; the topic takes the
    // assignment's `lock_at` / `unlock_at`.
    let mut assignment_validation = None;
    let graded = match graded_input {
        Some(input) => {
            if !can_create_assignment {
                return root_field_error(req, "createDiscussionTopic", &format!("invalid course: {context_id}"));
            }
            if for_checkpoints && let Some(error) = checkpoint_parent_error(input) {
                return root_field_error(req, "createDiscussionTopic", &error);
            }
            if for_checkpoints {
                let needs_due_date = input.get("postToSis") == Some(&Value::Bool(true))
                    && checkpoints.iter().any(|ck| {
                        super::helpers::list_items(ck.get("dates")).iter().any(|d| d["dueAt"].is_null())
                    })
                    && crate::routes::assignments::api_crud::load_sis_account_rules(
                        &req.call, pool, context_id, course_meta.as_ref().map_or(0, |c| c.account_id),
                    ).await?.0;
                if needs_due_date {
                    checkpoint_validation = Some("Due dates cannot be blank when Post to Sis is checked");
                } else if create_checkpoints.is_some() && gw12::course_restricts_quantitative_data(pool, context_id).await.map_err(db_err)? {
                    checkpoint_validation = Some("If Restrict Quantitative Data is enabled, checkpoints cannot be created");
                }
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, context_id).await?;
                if let Some(list) = &create_checkpoints {
                    crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, context_id, list).await?;
                }
            }
            let mut prepared = match super::ops_w12_writes::prepare_assignment(req, input, "createDiscussionTopic") {
                Ok(prepared) => prepared,
                Err(outcome) => return outcome,
            };
            // `submittable.assignment = @working_assignment`: the topic's sync
            // names the assignment after the topic before its first save
            prepared.insert("name".into(), Value::String(stored_title.to_string()));
            let params = super::ops_w12_writes::plan_graded_create(&prepared, effective_published, for_checkpoints, detached)?;
            let acct = Target::account(&env, course_meta.as_ref().map_or(0, |c| c.account_id))
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            let response = super::ops_w12_writes::run_graded_create(
                req,
                params,
                context_id,
                stored_message.map(str::to_string),
                detached,
                for_checkpoints,
                usize::from(delayed_post_at.is_some()),
            )
            .await?;
            let api = match assignment_result(req, response, Some(apollo), false, &mut assignment_validation) {
                Ok(value) => value,
                Err(outcome) => return outcome,
            };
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

    let graded = graded.filter(|_| !detached);
    let sync_attachment_locked =
        (!is_announcement && final_ws == "unpublished") || should_not_post_yet || should_lock_yet;
    // author has no initial-post hold on own new topic; a group discussion's author isn't subscribed
    // `create_participant` holds a non-member author's subscription (`:not_in_group`)
    let group_non_member = context_type == "Group"
        && !canvas_db::graphql_w12_inbox::has_group_membership(pool, context_id, req.user_id)
            .await
            .map_err(db_err)?;
    let author_subscribed = !is_announcement && group_category_id.is_none() && !group_non_member;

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
    topic_associations
        .apply(&uc_req, topic_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if detached {
        canvas_db::discussions_store::soft_delete_topic(
            pool, topic_id, context_type, context_id, "Announcement", req.call.ctx.app.test_mode, now,
        ).await.map_err(Fallback::after_write)?;
        gw7::touch_topic_participant_users(pool, topic_id, now).await.map_err(Fallback::after_write)?;
    } else if context_type == "Course" && graded.is_none() {
        if let Some(course) = &course_meta {
            scan_topic(req, course, topic_id, false).await.map_err(Fallback::after_write)?;
        }
    }
    if observer_alerts && !detached {
        crate::routes::discussions::enqueue_observer_alerts(pool, context_id, topic_id, now).await?;
    }
    if let Some(run_at) = delayed_post_at {
        enqueue_delayed_post_job(pool, is_announcement, topic_id, run_at, now).await?;
        if graded.is_some() && effective_published {
            crate::routes::assignments::refresh_participation_counts(pool, context_id, 1, now)
                .await.map_err(Fallback::after_write)?;
        }
    }
    // `refresh_subtopics`: each group's child topic copies a few of the root's attributes
    if let Some(groups) = &sub_groups {
        refresh_subtopics(req, pool, topic_id, group_category_id, groups, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if override_validation.is_none() && let Some(list) = &create_overrides {
        if let Some(error) = super::ops_w12_writes::apply_ungraded_overrides(req, context_id, topic_id, list)
            .await.map_err(Fallback::after_write)?
        {
            return Ok(error);
        }
    }

    if !detached && should_send_to_stream && !stream_recips.is_empty() {
        if let Some(mut fresh_topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? {
            // The in-memory `fancy_midnight` lock is `end_of_day`, nanoseconds
            // and all; only the column keeps microseconds.
            if fresh_topic.lock_at == lock_at && let Some(t) = lock_at && t.nanosecond() == 999_999_000 {
                fresh_topic.lock_at = Some(t + chrono::Duration::nanoseconds(999));
            }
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
                    crate::routes::graphql::StreamTimes::Fresh(&zone),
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

    if let Some(b) = ann_broadcast.filter(|_| !detached) {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, topic_id, stored_title, stored_message, now).await?;
    }
    // The assignment's overrides now exist. Limit the proposed audience
    // to its visible students and participating administrators.
    if graded.is_some() && topic_broadcast.is_some() {
        use crate::routes::discussions::{ResolvedContext, topic_stream};
        let course = canvas_db::serializer_rows::courses(pool, &[context_id]).await.map_err(db_err)?
            .pop().ok_or(Fallback::AFTER_WRITE)?;
        let topic = gdisc::find_topic(pool, topic_id).await.map_err(db_err)?.ok_or(Fallback::AFTER_WRITE)?;
        let users = topic_stream::participants_with_visibility(pool, &ResolvedContext::Course(course), &topic, now)
            .await.map_err(Fallback::after_write)?;
        topic_broadcast = crate::notifications::plan_new_topic_for_participants(
            pool, context_id, root_account_id, stored_message, None, users,
        ).await.map_err(Fallback::after_write)?;
    }
    if let Some(b) = topic_broadcast {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, topic_id, stored_title, stored_message, now).await.map_err(Fallback::after_write)?;
    }

    if let Some(validation) = override_validation {
        let messages: Vec<_> = validation["errors"].as_array().into_iter().flatten()
            .filter_map(|v| v.get("message").unwrap_or(v).as_str()).collect();
        return create_topic_errors(req, apollo, None, &messages);
    }
    if let Some(error) = assignment_validation {
        return error;
    }
    // CreateAssignment saves the topic with its own dates first. The
    // mutation then copies the saved assignment's dates, after the stream
    // item has been generated. The two saves can each schedule a post.
    let (lock_at, delayed_post_at) = if let Some((id, _, _)) = &graded {
        let assignment = gdisc::find_assignment_for_discussion(pool, *id)
            .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
        let lock = if let Some(t) = assignment.lock_at {
            let tz = course_zone(pool, course_meta.as_ref(), root_account_id).await.map_err(Fallback::after_write)?;
            Some(fancy_midnight_in(&tz, t))
        } else {
            None
        };
        let unlock = assignment.unlock_at;
        if lock != lock_at || unlock != delayed_post_at {
            canvas_db::assignments_store::update_discussion_topic_dates(
                pool, topic_id, unlock.map(Into::into), lock.map(Into::into), only_visible_to_overrides, now,
            ).await.map_err(Fallback::after_write)?;
            if let Some(run_at) = unlock.filter(|_| unlock != delayed_post_at) {
                enqueue_delayed_post_job(pool, false, topic_id, run_at, now).await.map_err(Fallback::after_write)?;
            }
        }
        (lock, unlock)
    } else {
        (lock_at, delayed_post_at)
    };

    // A validation payload commits CreateAssignment and the topic it
    // saved. A GraphQL::ExecutionError instead rolls the mutation back.
    if let Some(msg) = checkpoint_validation {
        return create_topic_validation_error(req, apollo, msg);
    }

    // 11. Build GraphQL response.
    // the checkpoints save after the topic (its stream item is already built)
    if let (Some(list), Some((asg_id, _, _))) = (&create_checkpoints, &graded) {
        let root = course_meta.as_ref().map_or(root_account_id, |c| c.root_account_id);
        let mut required = 0;
        for (c, input) in list.iter().zip(checkpoints) {
            if c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY {
                // The creator updates the reply count before saving this
                // checkpoint. Earlier saves survive RecordInvalid.
                let messages: &[&str] = match input["repliesRequired"].as_i64() {
                    None => &["can't be blank", "is not a number"],
                    Some(n) if n < 0 => &["must be greater than or equal to 0"],
                    Some(n) if n > 10 => &["must be less than or equal to 10"],
                    _ => &[],
                };
                if !messages.is_empty() {
                    return create_topic_errors(req, apollo, None, messages);
                }
            }
            crate::routes::assignments::checkpoints::create_discussion_checkpoint(
                &req.call, context_id, root, *asg_id, topic_id, required, c, now,
            )
            .await.map_err(Fallback::after_write)?;
            if c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY {
                required = c.replies_required;
            }
        }
        // Zero is valid until the reply checkpoint exists (final save!).
        if list.iter().any(|c| c.tag == crate::routes::assignments::checkpoints::REPLY_TO_ENTRY && c.replies_required == 0) {
            return create_topic_errors(req, apollo, None, &["must be greater than 0"]);
        }
        // the required-replies `update!` saves the topic, refreshing its children
        if let Some(groups) = &sub_groups {
            refresh_subtopics(req, pool, topic_id, group_category_id, groups, now)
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

pub(super) async fn all_courses(req: &GqlRequest) -> Result<Vec<gw10::EducatorCourseRow>, Fallback> {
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
        let labels: Vec<String> = courses
            .iter()
            .map(|c| nicknames.get(&c.id).cloned().unwrap_or_else(|| c.name.clone()))
            .collect();
        let any_non_ascii = labels.iter().any(|l| !l.is_ascii());
        if any_non_ascii {
            let ordered = canvas_db::users_rows::icu_order(pool, &labels)
                .await
                .map_err(db_err)?;
            let rank: std::collections::HashMap<&str, usize> = ordered
                .iter()
                .enumerate()
                .map(|(i, s)| (s.as_str(), i))
                .collect();
            courses.sort_by(|a, b| {
                let la = nicknames.get(&a.id).map(String::as_str).unwrap_or(&a.name);
                let lb = nicknames.get(&b.id).map(String::as_str).unwrap_or(&b.name);
                rank.get(la)
                    .copied()
                    .unwrap_or(usize::MAX)
                    .cmp(&rank.get(lb).copied().unwrap_or(usize::MAX))
                    .then_with(|| a.id.cmp(&b.id))
            });
        } else {
            courses.sort_by(|a, b| {
                let la = nicknames.get(&a.id).map(String::as_str).unwrap_or(&a.name);
                let lb = nicknames.get(&b.id).map(String::as_str).unwrap_or(&b.name);
                la.to_ascii_lowercase()
                    .cmp(&lb.to_ascii_lowercase())
                    .then_with(|| la.cmp(lb))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }

    Ok(courses)
}

async fn get_educator_courses(req: &GqlRequest, apollo: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let courses = all_courses(req).await?;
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
    crate::routes::discussions::entry_create::enqueue_create_materialized_view(pool, topic_id, now)
        .await
        .map_err(Fallback::after_write)
}

async fn sync_graded_entry_attachments(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    assignment_id: i64,
    author_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let subs = gw10::checkpoint_sub_assignments(pool, assignment_id)
        .await
        .map_err(db_err)?;
    let target_aids: Vec<i64> = if subs.len() == 2 {
        subs.into_iter().map(|(id, _)| id).collect()
    } else {
        vec![assignment_id]
    };
    for aid in target_aids {
        if let Some((sub_id, _, cur_atts)) = gw10::find_submission_basic(pool, aid, author_id)
            .await
            .map_err(db_err)?
        {
            gw7::sync_discussion_submission_attachments(
                pool,
                topic_id,
                author_id,
                sub_id,
                cur_atts.as_deref(),
                now,
            )
            .await
            .map_err(db_err)?;
        }
    }
    Ok(())
}

async fn clean_entry_message_for_update(req: &GqlRequest, raw: &str) -> Result<String, Fallback> {
    let uc_req = crate::user_content::Req::from(&req.call);
    let incoming = crate::user_content::process_incoming(&uc_req, raw).await?;
    crate::user_content::sanitize_entry(&incoming)
}

async fn update_discussion_entry_op(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_eid) = var_id(&req.variables, "discussionEntryId") else {
        return required_variable(req, "discussionEntryId");
    };
    let entry_id = match super::helpers::prepared_find_id(
        req,
        &raw_eid,
        "DiscussionEntry",
        "updateDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return root_field_error(req, "updateDiscussionEntry", "not found");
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
            // `DiscussionEntryPinningType`: thread, reply, none
            _ => {}
        }
    }

    let mut file_id: Option<i64> = None;
    let mut file_id_missing = false;
    if let Some(raw_fid) = var_id(&req.variables, "fileId") {
        match super::helpers::prepare_relay_or_legacy_id(&raw_fid, "Attachment") {
            super::helpers::Prepared::InvalidInput => {
                return super::helpers::path_invalid_input(req, &["updateDiscussionEntry"], &raw_fid);
            }
            super::helpers::Prepared::WrongType => {
                if !can_attach {
                    return entry_mut_validation_error(
                        req,
                        apollo,
                        "updateDiscussionEntry",
                        "UpdateDiscussionEntryPayload",
                        "message",
                        "Insufficient attach permissions",
                    );
                }
                file_id_missing = true;
            }
            super::helpers::Prepared::Id(t) => {
                if !t.trim().is_empty() && !can_attach {
                    return entry_mut_validation_error(
                        req,
                        apollo,
                        "updateDiscussionEntry",
                        "UpdateDiscussionEntryPayload",
                        "message",
                        "Insufficient attach permissions",
                    );
                }
                match crate::api::find::where_id(&t) {
                    Some(id) => file_id = Some(id),
                    None => file_id_missing = true,
                }
            }
        }
    }

    let (new_message, message_changed) = match req.variables.get("message") {
        Some(Value::String(raw)) => {
            let cleaned = clean_entry_message_for_update(req, raw).await?;
            let changed = entry.message.as_deref() != Some(cleaned.as_str());
            (Some(cleaned), changed)
        }
        // a `String`, already coerced
        _ => (entry.message.clone(), false),
    };

    let remove_attachment = opt_bool_map(&req.variables, "removeAttachment")?.unwrap_or(false);
    let mut new_attachment_id = if remove_attachment {
        None
    } else {
        entry.attachment_id
    };
    if file_id_missing {
        return root_field_error(req, "updateDiscussionEntry", "not found");
    }
    if let Some(fid) = file_id {
        if new_attachment_id != Some(fid) {
            let owner_id = gw7::find_attachment_owner(pool, fid).await.map_err(db_err)?;
            if owner_id.flatten() != Some(req.user_id) {
                return root_field_error(req, "updateDiscussionEntry", "not found");
            }
            new_attachment_id = Some(fid);
        }
    }

    let new_quoted_entry_id = if entry.parent_id.is_some() {
        var_id(&req.variables, "quotedEntryId")
            .and_then(|raw| super::ops_wave7::ruby_integer_cast(&raw))
    } else {
        entry.quoted_entry_id
    };

    let att_changed = new_attachment_id != entry.attachment_id;
    let editor_changed = entry.editor_id != Some(req.user_id);
    if message_changed || att_changed {
        crate::routes::lti::asset_processor_entry_precheck(&req.call.ctx, topic.assignment_id, topic.root_account_id, Some(req.user_id)).await.inspect_err(|_| crate::after_write::note_team("vice"))?;
    }

    let uc_req = crate::user_content::Req::from(&req.call);
    let assoc_owner = crate::user_content::Owner {
        class: "DiscussionEntry",
        id: Some(entry.id),
        context: Some((&topic.context_type, topic.context_id)),
        root_account_id: Some(topic.root_account_id),
        concern: None,
    };
    let assoc_plan = crate::user_content::plan_associations(
        &uc_req,
        new_message.as_deref(),
        &assoc_owner,
        Some(req.user_id),
    )
    .await?;

    let mention_ids = match new_message.as_deref() {
        Some(m) if m.contains("data-mention") => super::ops_wave7::extract_data_mention_ids(m)?,
        _ => Vec::new(),
    };
    let valid_mentions = gw7::existing_user_ids(pool, &mention_ids)
        .await
        .map_err(db_err)?;

    // Precheck view_entries BEFORE writing so any read-side fallback happens pre-write.
    let _ = view_entries(req, &topic, &[&entry], "read", false, true, apollo).await?;
    let touch_topic = message_changed || att_changed || editor_changed;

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
    if message_changed || att_changed {
        crate::routes::lti::notify_asset_processors_of_entry_ctx(&req.call.ctx, crate::routes::lti::AssetProcessorEntrySave {
            entry: entry.id, user: entry.user_id, assignment: topic.assignment_id, root_account: topic.root_account_id,
            deleted: false, current_user: Some(req.user_id),
        }).await.map_err(crate::routes::lti::after_notify)?;
    }

    if !assoc_plan.is_empty() {
        assoc_plan
            .apply(&uc_req, entry.id)
            .await
            .map_err(Fallback::after_write)?;
    }
    if !valid_mentions.is_empty() {
        gw7::ensure_mentions(pool, entry.id, &valid_mentions, topic.root_account_id, now)
            .await
            .map_err(db_err)?;
    }
    if att_changed {
        if let (Some(aid), Some(author_id)) = (topic.assignment_id, entry.user_id) {
            sync_graded_entry_attachments(pool, topic.id, aid, author_id, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    // A deleted entry's save: `clear_stream_items_on_destroy` ->
    // `StreamItem#regenerate!` on the topic's stream item
    if entry.deleted() {
        let short_name = match &ctx.course {
            Some(c) if topic.context_type == "Course" => gw12::course_short_name(pool, c.id).await.map_err(db_err)?,
            _ => ctx.group.as_ref().and_then(|g| g.name.clone()),
        };
        regenerate_topic_stream_item(pool, topic.id, short_name.as_deref().unwrap_or(""), crate::routes::graphql::StreamTimes::Loaded, now)
            .await
            .map_err(db_err)?;
    }
    if touch_topic {
        gw7::ensure_materialized_view(pool, topic.id, now)
            .await
            .map_err(db_err)?;
        enqueue_mv_update(pool, topic.id, now).await?;
    }
    // `after_save :context_module_action_later` (inline in test mode):
    // `DiscussionTopic#context_module_action(entry.user, :contributed)` on the
    // root topic's tags and its assignment's. A deleted entry's `:deleted`
    // skips the tags.
    if let (Some(course), Some(author)) = (ctx.course.as_ref(), entry.user_id)
        && !entry.deleted()
    {
        let module_topic_id = topic.root_topic_id.unwrap_or(topic.id);
        let mut contents: Vec<(&str, i64)> = vec![("DiscussionTopic", module_topic_id)];
        contents.extend(topic.assignment_id.map(|a| ("Assignment", a)));
        for content in &contents {
            crate::routes::discussions::module_action::context_module_action(
                &req.call.ctx,
                course.id,
                author,
                &[*content],
                crate::routes::discussions::module_action::ModuleAction::Contributed,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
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
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    let entry_id = match super::helpers::prepared_find_id(
        req,
        &raw_id,
        "DiscussionEntry",
        "deleteDiscussionEntry",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        return root_field_error(req, "deleteDiscussionEntry", "not found");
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
    let ctx = resolve_topic_context(pool, &topic).await?;

    let mut scope_users = vec![UserId(req.user_id)];
    if let Some(aid) = entry.user_id {
        if aid != req.user_id {
            scope_users.push(UserId(aid));
        }
    }
    let mut scope = GroupScope {
        users: scope_users,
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

    let (can_read, can_delete, author_read_as_admin) = flags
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
            let author_admin = entry.user_id.is_some_and(|au| {
                facts
                    .coursework
                    .discussion_topics
                    .get(&topic.id)
                    .is_some_and(|t| p.grants(t, Some(UserId(au)), "read_as_admin"))
            });
            (
                p.grants(&pe, Some(uid), "read"),
                p.grants(&pe, Some(uid), "delete"),
                author_admin,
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
            "message",
            "Insufficient permissions",
        );
    }

    if !entry.deleted() {
        crate::routes::lti::asset_processor_entry_precheck(&req.call.ctx, topic.assignment_id, topic.root_account_id, Some(req.user_id)).await.inspect_err(|_| crate::after_write::note_team("vice"))?;
    }
    let _ = view_entries(req, &topic, &[&entry], "read", false, true, apollo).await?;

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
    if !entry.deleted() {
        crate::routes::lti::notify_asset_processors_of_entry_ctx(&req.call.ctx, crate::routes::lti::AssetProcessorEntrySave {
            entry: entry.id, user: entry.user_id, assignment: topic.assignment_id, root_account: topic.root_account_id,
            deleted: true, current_user: Some(req.user_id),
        }).await.map_err(crate::routes::lti::after_notify)?;
    }
    // `SendToStream#clear_stream_items_on_destroy` -> `StreamItem#regenerate!` on the topic's stream item
    let short_name = match &ctx.course {
        Some(c) if topic.context_type == "Course" => gw12::course_short_name(pool, c.id).await.map_err(db_err)?,
        _ => ctx.group.as_ref().and_then(|g| g.name.clone()),
    };
    regenerate_topic_stream_item(pool, topic.id, short_name.as_deref().unwrap_or(""), crate::routes::graphql::StreamTimes::Loaded, now)
        .await
        .map_err(db_err)?;
    gw7::ensure_materialized_view(pool, topic.id, now)
        .await
        .map_err(db_err)?;
    enqueue_mv_update(pool, topic.id, now).await?;

    // `DiscussionEntry#update_topic_submission` & `ensure_submission(only_update: true)`
    if let (Some(aid), Some(author_id)) = (topic.assignment_id, entry.user_id) {
        let sub_asgs = gw10::checkpoint_sub_assignments(pool, aid)
            .await
            .map_err(db_err)?;
        let rem = gw10::active_user_entries_summary(pool, topic.id, author_id)
            .await
            .map_err(db_err)?;
        if sub_asgs.len() == 2 {
            let want_tag = if entry.parent_id.is_some() {
                "reply_to_entry"
            } else {
                "reply_to_topic"
            };
            if let Some((cp_aid, _)) = sub_asgs.iter().find(|(_, tag)| tag == want_tag) {
                if let Some((sub_id, _, _)) = gw10::find_submission_basic(pool, *cp_aid, author_id)
                    .await
                    .map_err(db_err)?
                {
                    let count = rem
                        .iter()
                        .filter(|(_, is_reply)| *is_reply == entry.parent_id.is_some())
                        .count();
                    let should_unsubmit = if entry.parent_id.is_some() {
                        count == 0 || (count as i32) < topic.reply_to_entry_required_count
                    } else {
                        count == 0
                    };
                    if should_unsubmit {
                        gw10::mark_submission_unsubmitted(pool, sub_id, now)
                            .await
                            .map_err(db_err)?;
                    }
                }
            }
        } else if let Some((sub_id, _, _)) = gw10::find_submission_basic(pool, aid, author_id)
            .await
            .map_err(db_err)?
        {
            if let Some((first_created, _)) = rem.first() {
                if *first_created > entry.created_at {
                    gw10::update_submission_submitted_at(pool, sub_id, *first_created, now)
                        .await
                        .map_err(db_err)?;
                }
            } else {
                gw10::mark_submission_unsubmitted(pool, sub_id, now)
                    .await
                    .map_err(db_err)?;
            }
        }
        sync_graded_entry_attachments(pool, topic.id, aid, author_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `DiscussionEntry#update_topic_subscription`
    if topic.require_initial_post && !author_read_as_admin {
        if let Some(author_id) = entry.user_id {
            let is_course_admin = if let Some(c) = &ctx.course {
                gdisc::course_admin_enrollment_user_ids(pool, c.id, &[author_id])
                    .await
                    .map_err(db_err)?
            } else {
                false
            };
            if !is_course_admin {
                let still_posted = gdisc::user_has_active_entry_in_topic(pool, topic.id, &[author_id])
                    .await
                    .map_err(db_err)?;
                if !still_posted {
                    let target_tid = if topic.is_root_topic() {
                        gdisc::child_topic_for_user(pool, topic.id, author_id)
                            .await
                            .map_err(db_err)?
                    } else {
                        Some(topic.id)
                    };
                    if let Some(tid) = target_tid {
                        gw10::unsubscribe_topic_participant(pool, tid, author_id, now)
                            .await
                            .map_err(db_err)?;
                    }
                }
            }
        }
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
    typename(&mut payload, apollo, "DeleteDiscussionEntryPayload");
    let mut data = Map::new();
    data.insert("deleteDiscussionEntry".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn restore_deleted_discussion_entry_op(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionEntryId") else {
        return required_variable(req, "discussionEntryId");
    };
    let entry_id = match super::helpers::prepare_relay_or_legacy_id(&raw_id, "DiscussionEntry") {
        super::helpers::Prepared::InvalidInput => {
            return super::helpers::path_invalid_input(req, &["restoreDeletedDiscussionEntry"], &raw_id);
        }
        super::helpers::Prepared::WrongType => return Err(Fallback::NOT_FOUND),
        super::helpers::Prepared::Id(t) => match crate::api::find::where_id(&t) {
            Some(id) => id,
            None => return Err(Fallback::NOT_FOUND),
        },
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = gdisc::find_entry(pool, entry_id).await.map_err(db_err)? else {
        // `RecordNotFound`, which this mutation doesn't rescue: the API 404
        return Err(Fallback::NOT_FOUND);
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
    let ctx = resolve_topic_context(pool, &topic).await?;

    let env = flag_env(&req.call).await?;
    let target = match topic.context_type.as_str() {
        "Course" => Target::load(&env, canvas_db::feature_flags::ContextRef::Course(topic.context_id))
            .await
            .map_err(super::raised::db_err)?
            .ok_or(Fallback::NOT_FOUND)?,
        "Group" => {
            if let Some(c) = &ctx.course {
                Target::load(&env, canvas_db::feature_flags::ContextRef::Course(c.id))
                    .await
                    .map_err(super::raised::db_err)?
                    .ok_or(Fallback::NOT_FOUND)?
            } else {
                Target::account(&env, ctx.root_account_id)
                    .await
                    .map_err(super::raised::db_err)?
            }
        }
        _ => unreachable!("resolve_topic_context accepts only Course and Group topics"),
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
    crate::routes::lti::asset_processor_entry_precheck(&req.call.ctx, topic.assignment_id, topic.root_account_id, Some(req.user_id)).await.inspect_err(|_| crate::after_write::note_team("vice"))?;
    let mention_ids = match entry.message.as_deref() {
        Some(m) if m.contains("data-mention") => super::ops_wave7::extract_data_mention_ids(m)?,
        _ => Vec::new(),
    };
    let valid_mentions = gw7::existing_user_ids(pool, &mention_ids)
        .await
        .map_err(db_err)?;
    let _ = view_entries(req, &topic, &[&entry], "read", false, true, apollo).await?;

    gw10::restore_deleted_discussion_entry(pool, entry.id, topic.id, topic.root_topic_id, now)
        .await
        .map_err(db_err)?;
    crate::routes::lti::notify_asset_processors_of_entry_ctx(&req.call.ctx, crate::routes::lti::AssetProcessorEntrySave {
        entry: entry.id, user: entry.user_id, assignment: topic.assignment_id, root_account: topic.root_account_id,
        deleted: false, current_user: Some(req.user_id),
    }).await.map_err(crate::routes::lti::after_notify)?;
    if !valid_mentions.is_empty() {
        gw7::ensure_mentions(pool, entry.id, &valid_mentions, topic.root_account_id, now)
            .await
            .map_err(db_err)?;
    }
    if let (Some(aid), Some(author_id)) = (topic.assignment_id, entry.user_id) {
        sync_graded_entry_attachments(pool, topic.id, aid, author_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    gw7::ensure_materialized_view(pool, topic.id, now)
        .await
        .map_err(db_err)?;
    enqueue_mv_update(pool, topic.id, now).await?;

    let Some(fresh) = gdisc::find_entry(pool, entry.id).await.map_err(db_err)? else {
        return Err(Fallback::AFTER_WRITE);
    };
    let Some(mut nodes) = view_entries(req, &topic, &[&fresh], "read", true, true, apollo)
        .await
        .map_err(Fallback::after_write)?
    else {
        return Err(Fallback::AFTER_WRITE);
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

/// The first topic save touches the date columns. A graded discussion
/// also syncs the fields assigned by DiscussionBase#process_common_inputs
/// into the assignment before generating its stream item.
fn update_stream_attributes(vars: &Map<String, Value>, graded: bool, removing: bool) -> Vec<&'static str> {
    let mut leading = vec!["unlock_at", "lock_at"];
    if !graded {
        return leading;
    }
    if vars.get("published") == Some(&Value::Bool(true)) {
        leading.push("last_reply_at");
    }
    for (var, column) in [
        ("discussionType", "discussion_type"), ("title", "title"),
        ("requireInitialPost", "require_initial_post"), ("allowRating", "allow_rating"),
        ("onlyGradersCanRate", "only_graders_can_rate"), ("onlyVisibleToOverrides", "only_visible_to_overrides"),
        ("podcastEnabled", "podcast_enabled"), ("podcastHasStudentPosts", "podcast_has_student_posts"),
        ("expanded", "expanded"), ("expandedLocked", "expanded_locked"),
        ("sortOrderLocked", "sort_order_locked"), ("message", "message"),
        ("published", "workflow_state"), ("todoDate", "todo_date"),
        ("groupCategoryId", "group_category_id"), ("sortOrder", "sort_order"),
    ] {
        if vars.contains_key(var) {
            leading.push(column);
        }
    }
    if (vars.contains_key("message") || vars.contains_key("title")) && !vars.get("assignment").is_some_and(Value::is_object)
        && !vars.contains_key("groupCategoryId")
    {
        leading.extend(["delayed_post_at", "editor_id", "workflow_state", "reply_to_entry_required_count",
            "context_type", "title"]);
        if vars.contains_key("message") {
            leading.push("assignment_id");
        }
    }
    // an assignment input (without a group category) writes the assignment
    // link and editor before `workflow_state`
    let assignment_first = vars.get("assignment").is_some_and(Value::is_object) && !vars.contains_key("groupCategoryId");
    leading.push("delayed_post_at");
    if !assignment_first {
        leading.push("workflow_state");
    }
    if vars.contains_key("locked") {
        leading.push("locked");
    }
    if !vars.contains_key("groupCategoryId") {
        if removing {
            leading.push("assignment_id");
        } else if assignment_first {
            leading.extend(["group_category_id", "assignment_id"]);
        }
        leading.push("editor_id");
    }
    if assignment_first {
        leading.push("workflow_state");
    }
    leading.extend(["reply_to_entry_required_count", "context_type", "message", "context_code", "discussion_type",
        "assignment_id"]);
    if !removing {
        leading.push("old_assignment_id");
    }
    leading.push("edited_at");
    leading
}

/// The leading attribute order of an announcement's stream item: `set_sections`
/// reads `is_section_specific` first, then the inputs (announcements skip
/// `todo_date` and `group_category_id`); `respect_context_lock_rules` writing
/// `locked` (an unlocked announcement, no `locked` input) puts it after `title`.
fn announcement_stream_attributes(vars: &Map<String, Value>, rule_locks: bool, scanned: bool) -> Vec<&'static str> {
    let mut leading = vec!["is_section_specific"];
    if vars.get("published") == Some(&Value::Bool(true)) {
        leading.push("last_reply_at");
    }
    for (var, column) in [
        ("discussionType", "discussion_type"), ("title", "title"),
        ("requireInitialPost", "require_initial_post"), ("allowRating", "allow_rating"),
        ("onlyGradersCanRate", "only_graders_can_rate"), ("onlyVisibleToOverrides", "only_visible_to_overrides"),
        ("podcastEnabled", "podcast_enabled"), ("podcastHasStudentPosts", "podcast_has_student_posts"),
        ("expanded", "expanded"), ("expandedLocked", "expanded_locked"),
        ("sortOrderLocked", "sort_order_locked"), ("message", "message"),
        ("published", "workflow_state"), ("sortOrder", "sort_order"),
    ] {
        if vars.contains_key(var) {
            leading.push(column);
        }
    }
    if vars.contains_key("lockAt") && !vars.contains_key("delayedPostAt") {
        leading.push("lock_at");
    }
    leading.extend(["unlock_at", "delayed_post_at"]);
    if vars.contains_key("lockAt") == vars.contains_key("delayedPostAt") {
        leading.push("lock_at");
    } else {
        leading.push("workflow_state");
    }
    let locked_input = vars.contains_key("locked");
    if locked_input {
        leading.push("locked");
    }
    if !vars.contains_key("groupCategoryId") {
        leading.push("editor_id");
    }
    leading.extend(["workflow_state", "reply_to_entry_required_count"]);
    // ResourceScannerService reads the title before stream serialization.
    if scanned {
        leading.push("title");
    }
    leading.extend(["context_code", "discussion_type",
        "assignment_id", "lock_at", "edited_at", "context_type", "title"]);
    if rule_locks && !locked_input {
        leading.push("locked");
    }
    leading
}

pub(super) async fn update_discussion_topic(req: &GqlRequest) -> Outcome {
    let vars = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    // `setCheckpoints: false` runs `DiscussionCheckpointDeleterService`; true does nothing
    // (`input.key?(:set_checkpoints) && !input[:set_checkpoints]`: null deletes too)
    let delete_checkpoints = matches!(vars.get("setCheckpoints"), Some(Value::Bool(false)) | Some(Value::Null));

    // A graded topic's `assignment` input runs `UpdateAssignment` (ported for
    // an existing assignment, after the early `save!` a `groupCategoryId` key makes).
    let graded_input = match vars.get("assignment") {
        Some(Value::Object(m)) if !m.is_empty() => Some(m),
        _ => None,
    };
    let checkpoints = super::helpers::list_items(vars.get("checkpoints"));
    // `groupCategoryId`: the topic's group category (a key with null clears it)
    let input_group_category: Option<Option<i64>> = match vars.get("groupCategoryId") {
        None => None,
        Some(v) if v.is_null() || super::helpers::id_text(v).trim().is_empty() => Some(None),
        Some(v) => Some(super::ops_wave7::ruby_integer_cast(&super::helpers::id_text(v))),
    };
    let ungraded_overrides = match vars.get("ungradedDiscussionOverrides") {
        None | Some(Value::Null) => None,
        // a list already; one value is a list of one
        v => Some(super::helpers::list_items(v).to_vec()),
    };
    let notify_users = matches!(vars.get("notifyUsers"), Some(Value::Bool(true)));
    // `fileId`: prepared via `relay_or_legacy_id_prepare_func("Attachment")`
    let file_id = match var_id(vars, "fileId") {
        None => None,
        Some(s) => match topic_prepared_id(req, &s, "Attachment", "updateDiscussionTopic") {
            Ok(id) => Some(id),
            Err(out) => return out,
        },
    };
    let Some(raw_topic_id) = var_id(vars, "discussionTopicId") else {
        return required_variable(req, "discussionTopicId");
    };
    let topic_id = match super::helpers::prepared_find_id(
        req,
        &raw_topic_id,
        "DiscussionTopic",
        "updateDiscussionTopic",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return root_field_error(req, "updateDiscussionTopic", "not found");
    };
    let guards = gw12::topic_update_guards(pool, topic.id).await.map_err(db_err)?;
    // A group child displays the root's assignment but must never edit it.
    let linked_id = topic.assignment_id.or(guards.old_assignment_id);
    let graded_input = graded_input.filter(|input| {
        (topic.root_topic_id.is_none() || linked_id.is_none())
            && (linked_id.is_some() || input.get("setAssignment") != Some(&Value::Bool(false)))
    });
    let assignment_id = if graded_input.is_some() { linked_id } else { topic.assignment_id };
    let creating_assignment = assignment_id.is_none() && graded_input.is_some();
    // `publish!` saves the unpublished topic before the inputs are applied
    let publishing = topic.workflow_state == "unpublished" && vars.get("published") == Some(&Value::Bool(true));
    // a course group's topic: ungraded, no announcement or group set, and
    // `update_ungraded_discussion` skips it
    let in_group = topic.context_type == "Group";
    if !matches!(topic.context_type.as_str(), "Course" | "Group") {
        return root_field_error(req, "updateDiscussionTopic", "insufficient permission");
    }
    let final_group_category = input_group_category.filter(|_| !topic.is_announcement()).unwrap_or(topic.group_category_id);
    let grouped = topic.root_topic_id.is_none()
        && (final_group_category.is_some() || topic.group_category_id.is_some());
    let group = if in_group {
        let Some(g) = gdisc::find_group_context(pool, topic.context_id).await.map_err(db_err)? else {
            return Err(Fallback::raised("NoMethodError", "undefined method 'grants_all_rights?' for nil".into()));
        };
        Some(g)
    } else {
        None
    };
    let parent_id = group.as_ref().map_or(topic.context_id, |g| g.context_id);
    let course = if group.as_ref().is_some_and(|g| g.context_type == "Account") {
        None
    } else {
        Some(gdisc::find_course_meta(pool, parent_id).await.map_err(db_err)?
            .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'user_can_manage_own_discussion_posts?' for nil".into()))?)
    };
    let account_id = course.as_ref().map_or(parent_id, |c| c.account_id);
    // the topic's context: the stream item's, and the one `touch_context` touches
    let (context_type, context_id) = match &group {
        Some(g) => ("Group", g.id),
        None => ("Course", parent_id),
    };
    let zone = crate::time_parse::request_zone(&req.call.ctx).await?;
    let course_unavail = course.as_ref().is_some_and(|c| c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now));

    // `discussion_topic.grants_right?(current_user, :update)`
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: course.iter().map(|c| CourseId(c.id)).collect(),
        groups: group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(topic.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    coursework_facts::load(
        pool,
        &mut facts,
        &CourseworkScope {
            assignments: topic.assignment_id.into_iter().collect(),
            discussion_topics: std::iter::once(topic.id).chain(topic.root_topic_id).collect(),
            ..CourseworkScope::default()
        },
    )
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let ptopic = PolicyTopic {
        id: topic.id,
        context: match &group {
            Some(g) => TopicContext::Group(g.id),
            None => TopicContext::Course(CourseId(parent_id)),
        },
        is_announcement: topic.is_announcement(),
        user_id: topic.user_id.map(UserId),
        workflow_state: topic.workflow_state.clone(),
        delayed_post_at: topic.delayed_post_at.map(Into::into),
        unlock_at: topic.unlock_at.map(Into::into),
        lock_at: topic.lock_at.map(Into::into),
        locked: topic.locked,
        could_be_locked: topic.could_be_locked,
        assignment_id: topic.assignment_id,
        root_topic_id: topic.root_topic_id,
        group_category_id: topic.group_category_id,
        allow_rating: topic.allow_rating,
        only_graders_can_rate: topic.only_graders_can_rate,
        is_section_specific: topic.is_section_specific,
        only_visible_to_overrides: topic.only_visible_to_overrides,
        // only `reply` reads these, and nothing asks it here
        threaded_or_has_replies: false,
        has_checkpoints: false,
    };
    let (can_update, can_attach, roster, admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let me = Some(UserId(req.user_id));
            let c = course.as_ref().map(|c| &facts.courses[&CourseId(c.id)]);
            let admin = c.is_some_and(|c| ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                .iter().any(|right| p.grants(c, me, right)));
            (p.grants(&ptopic, me, "update"), p.grants(&ptopic, me, "attach"), c.is_some_and(|c| p.grants(c, me, "read_roster")), admin)
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_update {
        return root_field_error(req, "updateDiscussionTopic", "insufficient permission");
    }
    if course.is_none() && (assignment_id.is_some() || creating_assignment) {
        return root_field_error(req, "updateDiscussionTopic", "not found");
    }
    // A stale cross-course link must not grant access to another course.
    if let Some(id) = assignment_id
        && !gw12::topic_assignment(pool, id).await.map_err(db_err)?.is_some_and(|a| a.context_id == parent_id)
    {
        return root_field_error(req, "updateDiscussionTopic", "not found");
    }
    let anonymous_state = match vars.get("anonymousState").and_then(Value::as_str) {
        None => topic.anonymous_state.as_deref(),
        Some(state) => {
            if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                return update_topic_field_error(req, "message", "Anonymity settings are locked due to a posted reply");
            }
            let set_assignment = graded_input.is_some_and(|g| g.get("setAssignment") == Some(&Value::Bool(true)));
            if state != "off" && (input_group_category.flatten().is_some() || set_assignment) {
                return update_topic_field_error(req, "message", "Anonymity settings are locked for group and/or graded discussions");
            }
            (state != "off").then_some(state)
        }
    };
    let sections = if topic.is_announcement() {
        let specific = vars.get("specificSections").and_then(Value::as_str);
        match announcement_sections(req, specific, context_id, !in_group, roster, admin, None).await {
            Ok(ids) => Some(ids),
            Err(response) => return response,
        }
    } else if topic.is_section_specific && vars.contains_key("ungradedDiscussionOverrides")
        && !in_group && topic.assignment_id.is_none() && graded_input.is_none()
    {
        Some(Vec::new())
    } else {
        None
    };
    let previous_sections = if topic.is_section_specific {
        canvas_db::discussions_store::topic_section_visibility_ids(pool, topic.id).await?
    } else {
        Vec::new()
    };
    let section_ids = sections.clone().unwrap_or_else(|| previous_sections.clone());
    // `unpublish!` saves before `process_common_inputs`; its validation refuses
    // an announcement, or a topic with student posts (`can_unpublish?`)
    let unpublishing = vars.get("published") == Some(&Value::Bool(false))
        && topic.workflow_state != "unpublished";
    let can_unpublish = if unpublishing || delete_checkpoints {
        if let Some(id) = topic.assignment_id {
            !canvas_db::assignments_store::assignment_has_student_submissions(pool, id).await.map_err(db_err)?
                && !canvas_db::assignments_store::assignment_subs_have_student_submissions(pool, id).await.map_err(db_err)?
        } else {
            let ids = if topic.is_root_topic() {
                gdisc::child_topics_for_root(pool, topic.id).await.map_err(db_err)?
                    .into_iter().map(|t| t.id).collect::<Vec<_>>()
            } else {
                vec![topic.id]
            };
            !match &group {
                // `Group#all_real_student_enrollments`: the course's, for the members
                Some(_) if course.is_none() => false,
                Some(g) => gw12::group_topic_has_student_entries(pool, topic.id, parent_id, g.id).await.map_err(db_err)?,
                None => gdisc::topic_has_student_entries(pool, &ids, Some(parent_id), None).await.map_err(db_err)?,
            }
        }
    } else {
        true
    };
    if unpublishing && (topic.is_announcement() || !can_unpublish) {
        const ANN: &str = "This topic cannot be set to draft state because it is an announcement.";
        const POSTS: &str = "This topic cannot be set to draft state because it contains posts.";
        let mut errors = vec![if topic.is_announcement() { ("workflow_state", ANN, ANN) } else { ("workflow_state", POSTS, POSTS) }];
        // `Announcement` also `validates :message, presence: true`
        if topic.is_announcement() && topic.message.as_deref().is_none_or(|m| m.trim().is_empty()) {
            errors.push(("message", "can't be blank", "blank"));
        }
        return Ok(crate::api::error::record_invalid(&req.call, &errors));
    }
    // `refresh_subtopics`: the groups whose child topics the save keeps in sync
    let sub_groups = if grouped {
        let groups = match final_group_category {
            Some(gc) => topic_groups(pool, gc).await?,
            None => vec![],
        };
        if let Some(gc) = final_group_category
            && topic.assignment_id.is_some()
            && let Some(nested) = graded_input.and_then(|g| g.get("groupCategoryId")).filter(|id| !id.is_null())
            && !super::helpers::id_text(nested).trim().is_empty()
            && super::helpers::id_text(nested) != gc.to_string()
        {
            return root_field_error(
                req,
                "updateDiscussionTopic",
                "Assignment group category id and discussion topic group category id do not match",
            );
        }
        Some(groups)
    } else {
        None
    };
    let new_file = match file_id {
        Some(fid) if Some(fid) != topic.attachment_id => {
            let Some(att) = gdisc::attachments_by_ids(pool, &[fid])
                .await
                .map_err(db_err)?
                .remove(&fid)
            else {
                return root_field_error(req, "updateDiscussionTopic", "not found");
            };
            // `raise ActiveRecord::RecordNotFound unless attachment.user == current_user`
            if gw7::find_attachment_owner(pool, fid).await.map_err(db_err)?.flatten() != Some(req.user_id) {
                return root_field_error(req, "updateDiscussionTopic", "not found");
            }
            if !can_attach {
                return update_topic_field_error(req, "message", "Insufficient attach permissions");
            }
            Some(att)
        }
        _ => None,
    };
    // `remove_attachment` runs after `file_id`, so it wins
    let remove_attachment = matches!(vars.get("removeAttachment"), Some(Value::Bool(true)));
    let new_file = if remove_attachment { None } else { new_file };
    let kept_file = match topic.attachment_id {
        Some(old) if !remove_attachment && new_file.is_none() => {
            // A dangling belongs_to loads as nil.
            gdisc::attachments_by_ids(pool, &[old]).await.map_err(db_err)?.remove(&old)
        }
        _ => None,
    };
    // `Announcement`'s own policy is planned once the new dates are known.
    // Non-announcement updates that don't transition `unpublished -> active`
    // and don't set `notify_users` never trigger `new_discussion_topic`.
    // `Announcement#respect_context_lock_rules` (before every save) locks it
    // in a course that locks all announcements
    let lock_rules = topic.is_announcement() && !in_group
        && canvas_db::notify_store::course_locks_announcements(pool, parent_id).await.map_err(db_err)?;

    // unpublish! saves before process_common_inputs, clearing the
    // stream and syncing the previous title to the assignment first.
    let unpublished = (topic.workflow_state == "unpublished" && !publishing) || unpublishing;
    if delete_checkpoints {
        if !can_unpublish {
            return update_topic_field_error(req, "message", "Checkpoints cannot be disabled after replies have been made.");
        }
        if checkpoints.is_empty() || graded_input.is_none() {
            let Some(id) = topic.assignment_id else {
                return Err(Fallback::raised("NoMethodError", "undefined method 'sub_assignments' for nil".into()));
            };
            if canvas_db::checkpoint_writes::active_checkpoints(pool, id).await.map_err(db_err)?.is_empty() {
                return Err(Fallback::raised("Checkpoints::NoCheckpointsFoundError", "Checkpoints not found".into()));
            }
        }
    }
    let stays_delayed = topic.workflow_state == "post_delayed"
        && !unpublished && vars.get("published") != Some(&Value::Bool(true));
    let last_reply_at = if vars.get("published") == Some(&Value::Bool(true)) {
        Some(now)
    } else {
        topic.last_reply_at
    };

    // discussion type
    let discussion_type = match vars.get("discussionType") {
        None | Some(Value::Null) => topic.discussion_type.clone().unwrap_or_else(|| "not_threaded".into()),
        Some(Value::String(s)) => {
            if s == "not_threaded" && guards.has_threaded_entries {
                return update_topic_field_error(
                    req,
                    "message",
                    "Cannot disable threaded replies when there are threaded messages under this discussion",
                );
            }
            s.clone()
        }
        Some(_) => topic.discussion_type.clone().unwrap_or_else(|| "not_threaded".into()),
    };

    let bool_in = |k: &str, cur: bool| -> bool {
        match vars.get(k) {
            None => cur,
            Some(Value::Bool(b)) => *b,
            // Explicit null sets column nil, which `default_values` coerces to false.
            Some(_) => false,
        }
    };
    let expanded = bool_in("expanded", topic.expanded);
    let expanded_locked = bool_in("expandedLocked", topic.expanded_locked);
    if expanded_locked && !expanded {
        if vars.contains_key("expanded") && vars.contains_key("expandedLocked") {
            return update_topic_field_error(
                req,
                "message",
                "Cannot set default thread state locked, when threads are collapsed",
            );
        }
        return Ok(crate::api::error::record_invalid(
            &req.call,
            &[("expanded_locked", "Cannot lock a collapsed discussion", "Cannot lock a collapsed discussion")],
        ));
    }
    let require_initial_post = bool_in("requireInitialPost", topic.require_initial_post);
    let allow_rating = bool_in("allowRating", topic.allow_rating);
    let only_graders_can_rate = bool_in("onlyGradersCanRate", topic.only_graders_can_rate);
    let only_visible_to_overrides = bool_in("onlyVisibleToOverrides", topic.only_visible_to_overrides);
    let podcast_enabled = bool_in("podcastEnabled", topic.podcast_enabled);
    let podcast_has_student_posts = bool_in("podcastHasStudentPosts", topic.podcast_has_student_posts);
    let sort_order_locked = bool_in("sortOrderLocked", topic.sort_order_locked);
    let locked = lock_rules
        || match vars.get("locked") {
            None | Some(Value::Null) => topic.locked,
            Some(Value::Bool(b)) => *b,
            Some(_) => topic.locked,
        };
    let sort_order = match vars.get("sortOrder") {
        None => topic.sort_order.clone(),
        Some(Value::String(s)) if s == "asc" || s == "desc" => s.clone(),
        Some(_) => "desc".to_string(),
    };

    // title / message (`DiscussionTopic#default_values`: blank/nil title -> "No Title")
    let raw_title = match vars.get("title") {
        None => topic.title.clone().unwrap_or_default(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => String::new(),
    };
    if raw_title.chars().count() > 255 {
        return Ok(crate::api::error::record_invalid(
            &req.call,
            &[("title", "is too long (maximum is 255 characters)", "too_long")],
        ));
    }
    let title = if raw_title.trim().is_empty() {
        "No Title".to_string()
    } else {
        raw_title
    };
    let uc_req = crate::user_content::Req::from(&req.call);
    let content_locked = guards.blueprint && crate::master_courses::content_tag_title_locked(
        pool, Some("DiscussionTopic"), Some(topic.id),
    ).await.map_err(db_err)?;
    let message: Option<String> = match vars.get("message").filter(|_| !content_locked) {
        None => topic.message.clone(),
        Some(Value::Null) => {
            if topic.message.as_deref().is_some_and(|m| !m.trim().is_empty()) {
                Some(String::new())
            } else {
                topic.message.clone()
            }
        }
        Some(Value::String(m)) => {
            let incoming = crate::user_content::process_incoming(&uc_req, m).await?;
            let sanitized = crate::user_content::sanitize(&incoming)?;
            if sanitized.trim().is_empty() && topic.message.as_deref().is_none_or(|t| t.trim().is_empty()) {
                topic.message.clone()
            } else {
                Some(sanitized)
            }
        }
        Some(_) => topic.message.clone(),
    };
    let topic_associations = crate::user_content::plan_associations(
        &uc_req,
        message.as_deref(),
        &crate::user_content::Owner {
            class: "DiscussionTopic",
            id: Some(topic.id),
            context: Some((topic.context_type.as_str(), topic.context_id)),
            root_account_id: Some(topic.root_account_id),
            concern: None,
        },
        Some(req.user_id),
    )
    .await?;

    // dates
    let dt_in = |k: &str, cur: Option<NaiveDateTime>| {
        if vars.contains_key(k) { date_time_input(vars.get(k)) } else { cur }
    };
    let todo_date = if topic.is_announcement() {
        topic.todo_date
    } else {
        dt_in("todoDate", topic.todo_date)
    };
    // `delayed_post_at=` writes `unlock_at` too; the reader prefers `unlock_at`.
    let cur_delayed = topic.unlock_at.or(topic.delayed_post_at);
    let delayed_post_at = dt_in("delayedPostAt", cur_delayed);
    let unlock_at = if vars.contains_key("delayedPostAt") { delayed_post_at } else { topic.unlock_at };
    let raw_lock_at = dt_in("lockAt", topic.lock_at);
    let removing = topic.assignment_id.is_some() && graded_input.is_some_and(|i| matches!(i.get("setAssignment"), Some(Value::Bool(false))));
    // after `UpdateAssignment` the topic takes the assignment input's
    // `lock_at` / `unlock_at` (nil when absent) and saves again; the early
    // `save!` already ran with the topic's own dates
    let assignment_raw_dates = match graded_input {
        Some(input) if !removing => Some((
            date_time_input(input.get("lockAt")),
            date_time_input(input.get("unlockAt")),
        )),
        _ => None,
    };
    // `default_values`: `CanvasTime.fancy_midnight` in the course's zone, every save
    let context_zone = if raw_lock_at.is_some() || assignment_raw_dates.is_some_and(|(l, _)| l.is_some()) {
        Some(course_zone(pool, course.as_ref(), topic.root_account_id).await?)
    } else {
        None
    };
    let fancy_midnight = |t: Option<NaiveDateTime>| Some(fancy_midnight_in(context_zone.as_ref()?, t?));
    let lock_at = fancy_midnight(raw_lock_at);
    // the early save's `delayed_post_at` column
    let delayed_col = if vars.contains_key("delayedPostAt") { delayed_post_at } else { topic.delayed_post_at };
    // the second save: `unlock_at=` writes both columns
    let assignment_dates = assignment_raw_dates.map(|(l, u)| (fancy_midnight(l), u));
    // Announcement#published? is always true, but an unpublished
    // announcement still has an administrators-only audience.
    let admins_only = unpublished || course_unavail || lock_at.is_some_and(|d| d < now);
    // `process_future_date_inputs` runs before fancy_midnight. An active
    // topic with an unchanged future date stays active.
    let delayed_changed = delayed_col != topic.delayed_post_at || unlock_at != topic.unlock_at;
    let not_yet = delayed_post_at.is_some_and(|d| d > now);
    let post_delayed = stays_delayed
        || (!unpublished && not_yet && (delayed_changed || raw_lock_at != topic.lock_at));
    let state_changes = unpublishing || (topic.workflow_state == "post_delayed") != post_delayed
        || (post_delayed && !creating_assignment && assignment_raw_dates.is_some());
    let file_locked = unpublished || not_yet || lock_at.is_some_and(|d| d < now);
    // an announcement update broadcasts only with `notify_users` (its state stays
    // active); `validates :message, presence: true`
    if topic.is_announcement() && message.as_deref().is_none_or(|m| m.trim().is_empty()) {
        return Ok(crate::api::error::record_invalid(
            &req.call,
            &[("message", "can't be blank", "blank")],
        ));
    }
    let (account_announcement, account_topic) = if course.is_none() && (notify_users || publishing) {
        crate::notifications::plan_account_group_notice(
            pool, context_id, topic.user_id.unwrap_or(req.user_id), message.as_deref(), topic.is_announcement(), locked,
        ).await?
    } else {
        (None, None)
    };
    let ann_broadcast = if course.is_none() {
        account_announcement
    } else if topic.is_announcement() && (notify_users || publishing) {
        // a delayed or locked announcement is `visible_to_admins_only?`
        crate::notifications::plan_context_announcement(
            pool,
            &crate::notifications::AnnouncementFacts {
                course_id: parent_id,
                root_account_id: topic.root_account_id,
                author: topic.user_id,
                locked,
                section_specific: !section_ids.is_empty(),
                message: message.as_deref(),
                admins_only: admins_only || post_delayed,
            },
            Some(&section_ids),
            group.as_ref().map(|g| g.id),
        )
        .await?
    } else {
        None
    };

    // `publish!`'s save: an unpublished topic becomes active (or post_delayed by
    // its stored date). Becoming active sends `New Discussion Topic` with the
    // stored title and message, and streams the topic as that save left it.
    let first_state = if cur_delayed.is_some_and(|d| d > now) { "post_delayed" } else { "active" };
    let mut first_row = None;
    let mut publish_recips = Vec::new();
    let mut graded_publish = None;
    let mut publish_broadcast = account_topic;
    if publishing && first_state == "active" {
        use crate::routes::discussions::{ResolvedContext, topic_stream};
        let ctx = if let Some(g) = &group {
            canvas_db::discussions_store::groups_by_ids(pool, &[g.id]).await.map_err(db_err)?.pop().map(ResolvedContext::Group)
        } else {
            canvas_db::serializer_rows::courses(pool, &[parent_id]).await.map_err(db_err)?.pop().map(ResolvedContext::Course)
        };
        let Some(ctx) = ctx else {
            return root_field_error(req, "updateDiscussionTopic", "not found");
        };
        let mut row = topic.clone();
        row.workflow_state = "active".into();
        row.last_reply_at = Some(now);
        row.posted_at = Some(now);
        row.updated_at = now;
        row.anonymous_state = anonymous_state.map(str::to_string);
        let stream = topic.cloned_item_id.is_none()
            && !canvas_db::discussions_store::topic_in_unpublished_module(pool, topic.id).await.map_err(db_err)?
            && !canvas_db::discussions_store::topic_locked_by_module(pool, topic.id, now).await.map_err(db_err)?;
        let notify = course.is_some() && !topic.is_announcement() && gw7::has_any_notification(pool, &["New Discussion Topic"]).await.map_err(db_err)?
            && canvas_db::notify_store::course_available(pool, parent_id).await.map_err(db_err)?;
        if topic.assignment_id.is_some() {
            // Student visibility excludes unpublished assignments. Defer
            // the audience until the assignment sync has published it.
            graded_publish = Some((ctx, stream, notify));
        } else {
            if stream {
                publish_recips = topic_stream::participants_with_visibility(pool, &ctx, &row, now).await?;
            }
            if notify {
                // Publishing broadcasts even when the stream is suppressed
                // by an unpublished module. The stored dates and overrides
                // determine the recipients before any inputs are applied.
                publish_broadcast = if let Some(g) = &group {
                    crate::notifications::plan_new_group_topic(
                        pool, g.id, parent_id, topic.root_account_id, topic.user_id, topic.message.as_deref(),
                    ).await?
                } else {
                    let users = topic_stream::participants_with_visibility(pool, &ctx, &row, now).await?;
                    crate::notifications::plan_new_topic_for_participants(
                        pool, parent_id, topic.root_account_id, topic.message.as_deref(),
                        topic.is_section_specific.then_some(previous_sections.as_slice()), users,
                    ).await?
                };
            }
        }
        first_row = Some(row);
    }

    if excessive_checkpoint_points(checkpoints) {
        return update_topic_field_error(req, "message", CHECKPOINT_POINTS_ERROR);
    }
    // The mutation checks forCheckpoints after CreateAssignment or
    // UpdateAssignment has already saved. A validation payload keeps those writes.
    let wants_checkpoints = checkpoints.len() == 2 && graded_input.is_some() && !removing;
    let missing_checkpoint_flag = wants_checkpoints
        && graded_input.is_some_and(|g| g.get("forCheckpoints") != Some(&Value::Bool(true)));
    let update_checkpoints = if wants_checkpoints && !missing_checkpoint_flag {
        match super::ops_w12_writes::parse_checkpoints(req, checkpoints, parent_id, assignment_id, false).await {
            Ok(list) => Some(list),
            Err(response) => return response,
        }
    } else {
        None
    };
    let prepared = if let Some(input) = graded_input {
        match super::ops_w12_writes::prepare_assignment(req, input, "updateDiscussionTopic") {
            Ok(prepared) => Some(prepared),
            Err(outcome) => return outcome,
        }
    } else {
        None
    };
    let graded_input = prepared.as_ref();
    let graded_remove = match (graded_input, topic.assignment_id) {
        (Some(input), Some(asg_id)) if removing => {
            let plan = super::ops_w12_writes::plan_graded_remove(&req.call, input, asg_id, topic.id).await?;
            if plan.override_errors.is_some() || !plan.validation.is_empty() {
                super::ops_w12_writes::finish_graded_remove(
                    &req.call, &plan, topic.id, topic.root_account_id, &title, message.as_deref(), false, now,
                ).await.map_err(Fallback::after_write)?;
                canvas_db::assignments_store::touch_course(pool, plan.course_id, now).await.map_err(Fallback::after_write)?;
                return super::ops_w12_writes::removal_errors(req, &plan);
            }
            Some(plan)
        }
        _ => None,
    };
    let apply_overrides = !topic.is_announcement() && !in_group
        && (graded_remove.is_some() || (topic.assignment_id.is_none() && graded_input.is_none()));
    if apply_overrides && graded_remove.is_none() && let Some(list) = &ungraded_overrides
        && let Some(error) = super::ops_w12_writes::validate_ungraded_overrides(req, parent_id, topic.id, list).await?
    {
        return Ok(error);
    }
    let mut assignment_validation = None;
    // Submittable#update_assignment syncs the saved topic even when
    // the caller omitted AssignmentUpdate. Its dates stay untouched.
    let sync_only = graded_input.is_none();
    let graded = match (graded_input, assignment_id) {
        (input, Some(asg_id)) if !removing && topic.root_topic_id.is_none() => {
            let plan = super::ops_w12_writes::plan_graded_topic(
                req,
                input,
                asg_id,
                &title,
                message.as_deref(),
                update_checkpoints.is_some(),
                final_group_category,
                !unpublished,
            )
            .await?;
            if delete_checkpoints {
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, parent_id).await?;
            }
            if let Some(list) = &update_checkpoints {
                if plan.converting {
                    // "Checkpoints cannot be enabled after replies have been made."
                    if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                        return update_topic_field_error(
                            req,
                            "message",
                            "Checkpoints cannot be enabled after replies have been made.",
                        );
                    }
                    crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, parent_id).await?;
                    crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, parent_id, list).await?;
                } else {
                    crate::routes::assignments::checkpoints::check_checkpoint_update_supported(
                        pool,
                        parent_id,
                        asg_id,
                        list,
                        req.call.ctx.app.test_mode,
                    )
                    .await?;
                }
            }
            let acct = Target::account(&env, account_id)
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            if topic.assignment_id.is_none() {
                super::ops_w12_writes::restore_topic_link(req, &plan, &title, !unpublished, now).await?;
            }
            let response = super::ops_w12_writes::run_graded_update(req, &plan, topic.id).await
                .map_err(|e| if topic.assignment_id.is_none() { Fallback::after_write(e) } else { e })?;
            let api = match assignment_result(req, response, None, true, &mut assignment_validation) {
                Ok(value) => value,
                Err(outcome) => return outcome,
            };
            Some((plan, api, checkpoints))
        }
        _ => None,
    };

    // write-safety-reset: creating an assignment excludes the graded update above
    let detached = creating_assignment && (in_group || topic.is_announcement());
    let graded_create = match graded_input {
        Some(input) if creating_assignment => {
            let for_checkpoints = input.get("forCheckpoints") == Some(&Value::Bool(true));
            if for_checkpoints && let Some(error) = checkpoint_parent_error(input) {
                return root_field_error(req, "updateDiscussionTopic", &error);
            }
            if let Some(list) = &update_checkpoints {
                if gw12::course_restricts_quantitative_data(pool, parent_id).await.map_err(db_err)? {
                    return update_topic_field_error(
                        req,
                        "message",
                        "If Restrict Quantitative Data is enabled, checkpoints cannot be created",
                    );
                }
                if gw12::topic_has_entries(pool, topic.id).await.map_err(db_err)? {
                    return update_topic_field_error(
                        req,
                        "message",
                        "Checkpoints cannot be enabled after replies have been made.",
                    );
                }
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, parent_id).await?;
                crate::routes::assignments::checkpoints::check_checkpoint_overrides(pool, parent_id, list).await?;
            }
            // `CreateAssignment` takes the topic's course and title
            let mut create_input = input.clone();
            create_input.remove("setAssignment");
            create_input.insert("courseId".into(), Value::String(parent_id.to_string()));
            create_input.insert("name".into(), Value::String(title.clone()));
            let params = super::ops_w12_writes::plan_graded_create(&create_input, !unpublished, for_checkpoints, detached)?;
            let acct = Target::account(&env, account_id)
                .await
                .map_err(super::raised::db_err)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            let response = super::ops_w12_writes::run_graded_create(
                req, params, parent_id, message.clone(), detached, for_checkpoints,
                if delayed_changed && delayed_post_at.is_some() { 2 } else { 0 },
            ).await?;
            let api = match assignment_result(req, response, None, false, &mut assignment_validation) {
                Ok(value) => value,
                Err(outcome) => return outcome,
            };
            let asg_id = api
                .get("id")
                .and_then(Value::as_i64)
                .ok_or(Fallback::AFTER_WRITE)?;
            Some((asg_id, api, checkpoints))
        }
        _ => None,
    };

    let graded_create = graded_create.filter(|_| !detached);
    let assignment_dates = assignment_dates.filter(|_| assignment_validation.is_none());
    // A validation payload with a saved parent carries only its id; the
    // saved assignment's state still drives `save_submittable`.
    let graded_published = match &graded {
        Some((_, api, _)) => Some(match api.get("published").and_then(Value::as_bool) {
            Some(published) => published,
            None => match api.get("id").and_then(Value::as_i64) {
                Some(id) => canvas_db::checkpoint_writes::assignment_workflow_state(pool, id)
                    .await
                    .map_err(db_err)?
                    .is_some_and(|state| state == "published"),
                None => false,
            },
        }),
        None => None,
    };
    let content_changed = message != topic.message || Some(&title) != topic.title.as_ref();
    let edited_at = if content_changed { Some(now) } else { topic.edited_at };
    // the assignment save's `save_submittable` set the state from the
    // assignment, and the final partial save leaves it alone
    let final_state = if topic.workflow_state == "deleted" {
        "deleted"
    } else if let Some(published) = graded_published {
        if published { "active" } else { "unpublished" }
    } else if unpublished {
        "unpublished"
    } else if post_delayed {
        "post_delayed"
    } else {
        "active"
    };

    gw12::update_topic(
        pool,
        &gw12::TopicUpdate {
            sections: sections.as_deref(),
            id: topic.id,
            title: &title,
            message: message.as_deref(),
            discussion_type: &discussion_type,
            anonymous_state,
            only_visible_to_overrides,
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
            delayed_post_at: assignment_dates.map_or(delayed_col, |(_, u)| u),
            unlock_at: assignment_dates.map_or(unlock_at, |(_, u)| u),
            lock_at: assignment_dates.map_or(lock_at, |(l, _)| l),
            locked,
            workflow_state: final_state,
            last_reply_at,
            posted_at: if publishing { Some(now) } else { topic.posted_at },
            edited_at,
            // The validation payload skips the final save with editor set.
            editor_id: if missing_checkpoint_flag || assignment_validation.is_some() { topic.editor_id } else { Some(req.user_id) },
            now,
        },
        context_type,
        context_id,
    )
    .await
    .map_err(db_err)?;
    topic_associations
        .apply(&uc_req, topic.id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if detached {
        let kind = if topic.is_announcement() { "Announcement" } else { "DiscussionTopic" };
        canvas_db::discussions_store::soft_delete_topic(
            pool, topic.id, context_type, context_id, kind, req.call.ctx.app.test_mode, now,
        ).await.map_err(Fallback::after_write)?;
        canvas_db::assignments_store::touch_course(pool, parent_id, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(asg_id) = graded_create.as_ref().map(|g| g.0)
        .or_else(|| graded.as_ref().map(|g| g.0.assignment.id))
        .filter(|id| Some(*id) != topic.assignment_id || Some(*id) != guards.old_assignment_id)
    {
        gw12::link_topic_assignment(pool, topic.id, asg_id).await.map_err(db_err)?;
    }

    if topic.is_announcement() && final_state == "active" && !not_yet && !in_group
        && (section_ids != previous_sections || topic.workflow_state == "post_delayed")
    {
        let participants = gw7::active_course_participant_ids(pool, parent_id, now).await?;
        let visible = if section_ids.is_empty() {
            participants
        } else {
            gw10::filter_users_with_section_visibility(pool, parent_id, &section_ids, &participants).await?
        };
        canvas_db::discussions_store::sync_announcement_participants(
            pool, topic.id, topic.root_account_id, &visible, section_ids != previous_sections, now,
        ).await.map_err(Fallback::after_write)?;
    }
    if unpublishing || (topic.is_announcement() && post_delayed && not_yet && delayed_changed) {
        crate::routes::discussions::clear_topic_stream_items(&req.call, pool, topic.id, now)
            .await.map_err(Fallback::after_write)?;
    }
    if delayed_changed {
        if let Some(run_at) = delayed_post_at {
            enqueue_delayed_post_job(pool, topic.is_announcement(), topic.id, run_at, now).await?;
            if graded_create.is_some() && !unpublished {
                crate::routes::assignments::refresh_participation_counts(pool, parent_id, 2, now)
                    .await.map_err(Fallback::after_write)?;
            }
        }
    }
    // the second save schedules again when its columns changed
    if let Some((_, Some(run_at))) = assignment_dates {
        if Some(run_at) != unlock_at || Some(run_at) != delayed_col {
            enqueue_delayed_post_job(pool, topic.is_announcement(), topic.id, run_at, now).await?;
        }
    }
    if let Some(att) = &new_file {
        // `sync_attachment_with_publish_state`: locked while the topic isn't
        // available (the early save, with the topic's own dates)
        gw12::attach_topic_file(pool, topic.id, att.id, file_locked, now).await.map_err(Fallback::after_write)?;
    } else if remove_attachment && topic.attachment_id.is_some() {
        gw12::detach_topic_file(pool, topic.id).await.map_err(db_err)?;
    } else if let Some(att) = &kept_file {
        // `publish!`'s save syncs it by the stored dates first
        if publishing {
            let first_locked = cur_delayed.is_some_and(|d| d > now) || topic.lock_at.is_some_and(|d| d < now);
            canvas_db::discussions_store::sync_attachment_publish_state(pool, att.id, first_locked, now)
                .await.map_err(Fallback::after_write)?;
        }
        let state_changes = if publishing { final_state != first_state } else { state_changes };
        if state_changes || locked != topic.locked {
            canvas_db::discussions_store::sync_attachment_publish_state(pool, att.id, file_locked, now)
                .await.map_err(Fallback::after_write)?;
        }
    }
    if let Some(groups) = &sub_groups {
        gw12::set_topic_group_category(pool, topic.id, final_group_category).await.map_err(db_err)?;
        refresh_subtopics(req, pool, topic.id, final_group_category, groups, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    // `update_associated_content_tags`: module items follow the title
    if guards.has_content_tags && Some(&title) != topic.title.as_ref() {
        canvas_db::assignments_store::sync_content_tags(pool, "DiscussionTopic", topic.id, &title, "active", now)
            .await
            .map_err(db_err)?;
    }

    // `publish!`'s save fixes the attribute order every later stream item of
    // this request keeps (a saved record's attributes no longer move)
    let publish_leading = publishing.then(|| {
        let mut leading = vec![];
        if vars.get("anonymousState").is_some_and(Value::is_string) {
            leading.push("anonymous_state");
        }
        leading.extend(["workflow_state", "last_reply_at", "posted_at", "reply_to_entry_required_count"]);
        leading
    });
    if let (Some((ctx, stream, notify)), Some(row)) = (graded_publish, &first_row) {
        let users = crate::routes::discussions::topic_stream::participants_with_visibility(pool, &ctx, row, now)
            .await.map_err(Fallback::after_write)?;
        if notify {
            publish_broadcast = crate::notifications::plan_new_topic_for_participants(
                pool, parent_id, topic.root_account_id, topic.message.as_deref(),
                topic.is_section_specific.then_some(previous_sections.as_slice()), users.clone(),
            ).await.map_err(Fallback::after_write)?;
        }
        if stream {
            publish_recips = users;
        }
    }
    // `publish!`'s save streams the topic it just made active
    if let (Some(row), false) = (&first_row, publish_recips.is_empty()) {
        if let Some(extra) = gw7::stream_topic_extra(pool, topic.id).await.map_err(Fallback::after_write)? {
            let (total_root, latest) = gw7::latest_root_entries_for_stream(pool, topic.id, 3)
                .await
                .map_err(Fallback::after_write)?;
            let short_name = match &group {
                Some(g) => g.name.clone(),
                None => gw12::course_short_name(pool, parent_id).await.map_err(Fallback::after_write)?,
            };
            let can_see = if row.require_initial_post {
                Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, group.is_none().then_some(parent_id)).await.map_err(Fallback::after_write)?)
            } else {
                None
            };
            let leading = publish_leading.clone().unwrap_or_default();
            // the stored attachment, before `remove_attachment` or `file_id`
            let stored_file = match topic.attachment_id {
                Some(a) => gw7::topic_attachment_summary(pool, a).await.map_err(Fallback::after_write)?,
                None => None,
            };
            let yaml = super::ops_wave7::topic_stream_yaml_ordered(
                row,
                &extra,
                total_root,
                &latest,
                short_name.as_deref().unwrap_or(""),
                can_see.as_deref(),
                stored_file.as_ref().map(|(id, name)| (*id, name.as_deref())),
                crate::routes::graphql::StreamTimes::Loaded,
                &leading,
            );
            let read_states = gw7::topic_participant_read_states(pool, topic.id, &publish_recips)
                .await
                .map_err(Fallback::after_write)?;
            gw7::upsert_discussion_topic_stream_item(
                pool, topic.id, context_type, context_id, &yaml, &publish_recips, &read_states, now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
    }
    if let Some(b) = publish_broadcast {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, topic.id, topic.title.as_deref().unwrap_or(""), topic.message.as_deref(), now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `on_update_send_to_streams`: content changes regenerate the stream item.
    let fresh = gdisc::find_topic(pool, topic.id)
        .await
        .map_err(db_err)?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    if guards.blueprint {
        let mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic.id)
            .await.map_err(Fallback::after_write)?;
        let changed = [
            (topic.title != fresh.title).then_some("title"),
            (topic.message != fresh.message).then_some("message"),
            (topic.require_initial_post != fresh.require_initial_post).then_some("require_initial_post"),
            (topic.discussion_type != fresh.discussion_type).then_some("discussion_type"),
            (topic.locked != fresh.locked).then_some("locked"),
            (topic.allow_rating != fresh.allow_rating).then_some("allow_rating"),
            (topic.only_graders_can_rate != fresh.only_graders_can_rate).then_some("only_graders_can_rate"),
            (topic.sort_order != fresh.sort_order).then_some("sort_order"),
            (topic.expanded != fresh.expanded).then_some("expanded"),
            (topic.sort_order_locked != fresh.sort_order_locked).then_some("sort_order_locked"),
            (topic.expanded_locked != fresh.expanded_locked).then_some("expanded_locked"),
            (topic.group_category_id != fresh.group_category_id).then_some("group_category_id"),
            (topic.workflow_state != fresh.workflow_state).then_some("workflow_state"),
            (topic.unlock_at != fresh.unlock_at).then_some("unlock_at"),
            (topic.delayed_post_at != fresh.delayed_post_at).then_some("delayed_post_at"),
            (topic.lock_at != fresh.lock_at).then_some("lock_at"),
            (topic.todo_date != fresh.todo_date).then_some("todo_date"),
            (topic.only_visible_to_overrides != fresh.only_visible_to_overrides).then_some("only_visible_to_overrides"),
            (topic.assignment_id != fresh.assignment_id).then_some("assignment_id"),
        ].into_iter().flatten().collect::<Vec<_>>();
        crate::master_courses::mark_downstream_if_child(
            pool, "DiscussionTopic", topic.id, mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::DiscussionTopic, &changed, false, now,
        ).await.map_err(Fallback::after_write)?;
    }
    let mut scanned = false;
    if let Some(course) = &course && !in_group && (content_changed || fresh.workflow_state != topic.workflow_state || topic.assignment_id != fresh.assignment_id) {
        if let Some(id) = fresh.assignment_id.filter(|_| topic.assignment_id.is_some()) {
            if automatic_scanning(&env, course.root_account_id).await.map_err(Fallback::after_write)?
                && crate::routes::discussions::topic_checker_enabled(&env, parent_id, account_id)
                    .await.map_err(Fallback::after_write)?.0
                && canvas_db::accessibility_scans::last_course_scan(pool, parent_id).await.map_err(db_err)?
                    .is_some_and(|p| p.workflow_state == "completed")
                && let Some(asg) = canvas_db::assignments_store::find_active_assignment_meta(pool, parent_id, id)
                    .await.map_err(db_err)?
                && !matches!(asg.submission_types.as_deref(), Some("online_quiz" | "external_tool"))
            {
                crate::routes::assignments::queue_assignment_scan(
                    pool, &asg, account_id, course.root_account_id, now, req.call.ctx.app.test_mode,
                ).await.map_err(Fallback::after_write)?;
            }
        } else {
            scanned = scan_topic(req, course, topic.id, fresh.assignment_id.is_some()).await.map_err(Fallback::after_write)?;
        }
    }
    // `should_send_to_stream`: not before its date, and not unpublished
    if !detached && content_changed && !not_yet && (!unpublished || topic.is_announcement()) {
        let recips = if let Some(g) = &group {
            // `DiscussionTopic#participants`: the group's, plus the author
            let mut users = gw7::active_group_participant_ids(pool, g.id, course.as_ref().map(|c| c.id), now).await.map_err(db_err)?;
            users.extend(fresh.user_id);
            users.sort_unstable();
            users.dedup();
            users
        } else if admins_only {
            gw12::active_course_admin_ids(pool, parent_id, now).await.map_err(db_err)?
        } else {
            gw7::active_course_participant_ids(pool, parent_id, now).await.map_err(db_err)?
        };
        let recips = if !section_ids.is_empty() && !admins_only && !in_group {
            gw10::filter_users_with_section_visibility(pool, parent_id, &section_ids, &recips).await.map_err(db_err)?
        } else {
            recips
        };
        if !recips.is_empty() {
            if let Some(mut extra) = gw7::stream_topic_extra(pool, topic.id).await.map_err(db_err)? {
                let (total_root, latest) = gw7::latest_root_entries_for_stream(pool, topic.id, 3)
                    .await
                    .map_err(db_err)?;
                // With a `groupCategoryId` key the mutation saves once before
                // setting `editor`; that first save regenerates the stream item.
                let mut streamed = fresh.clone();
                // `set_discussion_assignment_association` unlinked the assignment
                // before the save that regenerates the stream item
                if removing {
                    extra.old_assignment_id = streamed.assignment_id.or(extra.old_assignment_id);
                    streamed.assignment_id = None;
                }
                let early_save = vars.contains_key("groupCategoryId");
                if early_save || creating_assignment {
                    streamed.editor_id = topic.editor_id;
                    if creating_assignment && early_save {
                        // The assignment did not yet exist at the first save.
                        streamed.assignment_id = topic.assignment_id;
                        extra.old_assignment_id = guards.old_assignment_id;
                    }
                    // and it has the topic's own dates, not the assignment's
                    streamed.unlock_at = unlock_at;
                    streamed.delayed_post_at = delayed_col;
                    streamed.lock_at = lock_at;
                }
                let short_name = match &group {
                    Some(g) => g.name.clone(),
                    None => gw12::course_short_name(pool, parent_id).await.map_err(db_err)?,
                };
                let can_see = if fresh.require_initial_post {
                    let cid = group.is_none().then_some(parent_id);
                    Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, cid).await.map_err(db_err)?)
                } else {
                    None
                };
                let leading = publish_leading
                    .clone()
                    .unwrap_or_else(|| {
                        if !topic.is_announcement() {
                            return update_stream_attributes(vars, topic.assignment_id.is_some(), removing);
                        }
                        let mut attrs = announcement_stream_attributes(vars, lock_rules && !topic.locked, scanned);
                        // default_values normalizes a legacy locked state before
                        // lazy attributes are read. A group announcement checks
                        // the message even without a message input.
                        if topic.workflow_state == "locked" {
                            attrs.truncate(attrs.iter().position(|&a| a == "context_code").unwrap_or(attrs.len()));
                        } else if (in_group || unpublished) && !attrs.contains(&"message")
                            && let Some(index) = attrs.iter().position(|&a| a == "assignment_id")
                        {
                            attrs.insert(index, "message");
                        }
                        attrs
                    });
                let yaml = super::ops_wave7::topic_stream_yaml_ordered(
                    &streamed,
                    &extra,
                    total_root,
                    &latest,
                    short_name.as_deref().unwrap_or(""),
                    can_see.as_deref(),
                    new_file.as_ref().or(kept_file.as_ref()).map(|a| (a.id, a.display_name.as_deref())),
                    crate::routes::graphql::StreamTimes::Loaded,
                    &leading,
                );
                let read_states = gw7::topic_participant_read_states(pool, topic.id, &recips)
                    .await
                    .map_err(db_err)?;
                // Without a preliminary topic save, assignment sync
                // regenerates the stream before the editor's final save.
                let sync = !early_save && !sync_only && graded.is_some() && message != topic.message;
                for _ in 0..=usize::from(sync) {
                    gw7::upsert_discussion_topic_stream_item(
                        pool, topic.id, context_type, context_id, &yaml, &recips, &read_states, now,
                    )
                    .await
                    .map_err(Fallback::after_write)?;
                }
            }
        }
    }

    if final_state == "deleted" {
        gw12::discard_deleted_topic_stream(pool, topic.id).await.map_err(Fallback::after_write)?;
    }

    if let Some(b) = ann_broadcast {
        let base = crate::notifications::base_url(&req.call.ctx);
        b.send(pool, &base, fresh.id, fresh.title.as_deref().unwrap_or(""), fresh.message.as_deref(), now).await?;
    }

    let mut dt = Map::new();
    dt.insert("_id".into(), Value::String(fresh.id.to_string()));
    dt.insert("contextType".into(), Value::String(context_type.into()));
    dt.insert("title".into(), json!(fresh.title));
    dt.insert("message".into(), json!(fresh.message));
    dt.insert("published".into(), Value::Bool(topic.is_announcement() || fresh.workflow_state != "unpublished"));
    dt.insert("requireInitialPost".into(), Value::Bool(fresh.require_initial_post));
    dt.insert("anonymousState".into(), json!(fresh.anonymous_state));
    let in_zone = |t: Option<NaiveDateTime>| {
        t.map_or(Value::Null, |t| Value::String(crate::page::env_helpers::iso8601_in(&zone, t)))
    };
    dt.insert("delayedPostAt".into(), in_zone(fresh.unlock_at.or(fresh.delayed_post_at)));
    dt.insert("lockAt".into(), in_zone(fresh.lock_at));
    dt.insert("discussionType".into(), json!(fresh.discussion_type));
    dt.insert("isAnonymousAuthor".into(), Value::Bool(fresh.is_anonymous_author));
    dt.insert("allowRating".into(), Value::Bool(fresh.allow_rating));
    dt.insert("onlyGradersCanRate".into(), Value::Bool(fresh.only_graders_can_rate));
    dt.insert("onlyVisibleToOverrides".into(), Value::Bool(fresh.only_visible_to_overrides));
    dt.insert("todoDate".into(), in_zone(fresh.todo_date));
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
            edit_v2_attachment_json(req, att, true, file_locked, no_verifier, true, now).await?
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
    if let Some(plan) = &graded_remove {
        // `set_discussion_assignment_association` unlinks the assignment before
        // the topic saves, so `sync_assignment` finds none: the destroyed
        // assignment keeps its own title and description
        let kept = |k: &str| match plan.pre.get(k) {
            Some(canvas_core::yaml::Value::Str(s)) => Some(s.clone()),
            _ => None,
        };
        let (kept_title, kept_description) = (kept("title").unwrap_or_default(), kept("description"));
        super::ops_w12_writes::finish_graded_remove(
            &req.call, plan, topic.id, topic.root_account_id, &kept_title, kept_description.as_deref(), true, now,
        )
        .await?;
        if plan.checkpointed {
            dt.insert("replyToEntryRequiredCount".into(), json!(0));
        }
    }
    if apply_overrides && let Some(list) = &ungraded_overrides {
        if let Some(error) = super::ops_w12_writes::apply_ungraded_overrides(req, parent_id, topic.id, list)
            .await.map_err(Fallback::after_write)?
        {
            return Ok(error);
        }
    }
    if let Some(error) = assignment_validation {
        return error;
    }
    if missing_checkpoint_flag {
        return update_topic_field_error(
            req, "message", "If checkpoints are defined, forCheckpoints: true must be provided to the discussion topic assignment.",
        );
    }
    if let (Some(list), Some((plan, _, _))) = (&update_checkpoints, &graded) {
        let mut required = fresh.reply_to_entry_required_count;
        let mut changed_override_cps = Vec::new();
        let mut any_destroyed = false;
        let mut aggregate_points = plan.converting;
        for c in list {
            if plan.converting {
                crate::routes::assignments::checkpoints::create_checkpoint_with_grades(
                    &req.call,
                    parent_id,
                    topic.root_account_id,
                    plan.assignment.id,
                    topic.id,
                    required,
                    c,
                    !delete_checkpoints,
                    now,
                )
                .await.map_err(Fallback::after_write)?;
            } else {
                let res = crate::routes::assignments::checkpoints::update_discussion_checkpoint(
                    &req.call,
                    parent_id,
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
            parent_id,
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
            crate::routes::assignments::checkpoints::create_checkpoint_with_grades(
                &req.call,
                parent_id,
                topic.root_account_id,
                *asg_id,
                topic.id,
                required,
                c,
                !delete_checkpoints,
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
    if delete_checkpoints && let Some(id) = graded.as_ref().map(|g| g.0.assignment.id)
        .or_else(|| graded_create.as_ref().map(|g| g.0))
    {
        crate::routes::assignments::checkpoints::delete_discussion_checkpoints(
            &req.call,
            parent_id,
            id,
            topic.id,
            // `setCheckpoints: false` after `UpdateAssignment`'s save
            &["only_visible_to_overrides", "due_at"],
            update_checkpoints.is_some() && (graded_create.is_some() || graded.as_ref().is_some_and(|g| g.0.converting)),
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        dt.insert("replyToEntryRequiredCount".into(), json!(0));
    }
    // the checkpoint services' topic saves refresh the children again
    if let (Some(groups), true) = (&sub_groups, update_checkpoints.is_some() || delete_checkpoints || graded_remove.as_ref().is_some_and(|p| p.checkpointed)) {
        refresh_subtopics(req, pool, topic.id, final_group_category, groups, now).await.map_err(crate::api::Fallback::after_write)?;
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
            let acct = Target::account(&env, account_id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            super::ops_w12_writes::removed_assignment_json(req, plan, checkpoints).await.map_err(crate::api::Fallback::after_write)?
        }
        (None, None) if topic.root_topic_id.is_some() && topic.assignment_id.is_some() => {
            let id = topic.assignment_id.unwrap();
            let api = crate::routes::assignments::api_crud::assignment_api_json(&req.call, parent_id, id)
                .await.map_err(Fallback::after_write)?;
            let acct = Target::account(&env, account_id).await.map_err(Fallback::after_write)?;
            let enabled = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
            super::ops_w12_writes::graded_topic_assignment_json(req, id, &api, enabled, false)
                .await.map_err(Fallback::after_write)?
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
    req: &GqlRequest,
    pool: &canvas_db::PgPool,
    topic_id: i64,
    group_category_id: Option<i64>,
    groups: &[(i64, String)],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut kept = Vec::new();
    if let Some(gc) = group_category_id {
        let root = gdisc::find_topic(pool, topic_id).await.map_err(db_err)?.ok_or(Fallback::AFTER_WRITE)?;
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
            // The new child's own save broadcasts to its group (`new_discussion_topic`)
            if child.1 && root.workflow_state == "active" && root.context_type == "Course"
                && let course = root.context_id
                && gw7::has_any_notification(pool, &["New Discussion Topic"]).await.map_err(db_err)?
                && canvas_db::notify_store::course_available(pool, course).await.map_err(db_err)?
                && let Some(b) = crate::notifications::plan_new_group_topic(
                    pool, *gid, course, root.root_account_id, author, root.message.as_deref(),
                ).await.map_err(Fallback::after_write)?
            {
                let base = crate::notifications::base_url(&req.call.ctx);
                b.send(pool, &base, child.0, &child_title, root.message.as_deref(), now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            kept.push(child.0);
        }
    }
    gw12::copy_topic_attachment_associations(pool, topic_id, &kept, now).await.map_err(db_err)?;
    gw12::delete_other_child_topics(pool, topic_id, &kept).await.map_err(db_err)?;
    Ok(())
}

/// `root_account.feature_enabled?(:accessibility_automatic_scanning)`.
async fn automatic_scanning(env: &canvas_flags::Env<'_>, root_account_id: i64) -> Result<bool, Fallback> {
    let target = Target::account(env, root_account_id).await.map_err(super::raised::db_err)?;
    Ok(env.feature_enabled(&target, "accessibility_automatic_scanning").await.unwrap_or(false))
}

/// DiscussionBase#set_sections and verify_specific_section_visibilities.
async fn announcement_sections(
    req: &GqlRequest,
    specific: Option<&str>,
    context_id: i64,
    course: bool,
    roster: bool,
    admin: bool,
    create: Option<bool>,
) -> Result<Vec<i64>, Outcome> {
    if create.is_none() && specific == Some("") {
        let message = "Section specific topics must have sections";
        return Err(Ok(crate::api::error::record_invalid(&req.call, &[("is_section_specific", message, message)])));
    }
    let Some(raw) = specific.filter(|s| !s.is_empty() && *s != "all") else {
        return Ok(Vec::new());
    };
    let field = if create.is_some() { "createDiscussionTopic" } else { "updateDiscussionTopic" };
    let missing = || root_field_error(req, field, if create.is_some() { "Not found" } else { "not found" });
    let mut ids = Vec::new();
    for part in raw.split_terminator(',') {
        ids.push(crate::api::find::find_id(part.trim()).map_err(Err)?.ok_or_else(missing)?);
    }
    ids.sort_unstable();
    ids.dedup();
    let pool = req.call.ctx.app.db.default_pool();
    if gw10::existing_course_section_ids(pool, &ids).await.map_err(|e| Err(db_err(e)))?.len() != ids.len() {
        return Err(missing());
    }
    if course {
        let enrollments = gw10::user_course_enrollment_sections(pool, context_id, req.user_id)
            .await.map_err(|e| Err(db_err(e)))?;
        let limited = !enrollments.is_empty() && enrollments.iter().all(|(_, limit, _)| *limit);
        let students = !enrollments.is_empty() && enrollments.iter().all(|(_, _, ty)| {
            matches!(ty.as_str(), "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment")
        });
        if !(roster || admin) || (limited && admin) || students {
            let invalid: Vec<_> = gw10::active_course_section_ids_in(pool, context_id, &ids)
                .await.map_err(|e| Err(db_err(e)))?.into_iter()
                .filter(|id| !enrollments.iter().any(|(sid, _, _)| id == sid))
                .map(|id| id.to_string()).collect();
            if !invalid.is_empty() {
                let msg = format!("You do not have permissions to modify discussion for section(s) {}", invalid.join(", "));
                return Err(match create {
                    Some(apollo) => create_topic_validation_error(req, apollo, &msg),
                    None => update_topic_field_error(req, "message", &msg),
                });
            }
        }
    }
    Ok(ids)
}

/// Accessibility::Scannable runs after commit, and only after the course's
/// initial scan. Grading a previously ungraded discussion removes its scan.
async fn scan_topic(
    req: &GqlRequest,
    course: &gdisc::CourseMetaRow,
    topic_id: i64,
    became_graded: bool,
) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    if !automatic_scanning(&env, course.root_account_id).await? {
        return Ok(false);
    }
    let Some(sa) = env.site_admin_id else { return Ok(false) };
    let site = Target::account(&env, sa).await?;
    let (enabled, account_checker) = crate::routes::discussions::topic_checker_enabled(&env, course.id, course.account_id).await?;
    if !enabled || !env.feature_enabled(&site, "a11y_checker_additional_resources").await?
        || !canvas_db::accessibility_scans::last_course_scan(pool, course.id).await?.is_some_and(|p| p.workflow_state == "completed")
    {
        return Ok(false);
    }
    if !account_checker
        && !env.feature_enabled(&site, "a11y_checker_ga2_features").await?
    {
        return Ok(false);
    }
    if became_graded {
        gw12::clear_topic_scans(pool, topic_id, false).await?;
    } else if let Some(topic) = canvas_db::discussions_store::find_topic(pool, "Course", course.id, topic_id, true).await? {
        crate::routes::discussions::queue_topic_scan(pool, &topic, course.account_id, req.call.ctx.clock.now_naive(), req.call.ctx.app.test_mode).await?;
        return Ok(true);
    }
    Ok(false)
}
