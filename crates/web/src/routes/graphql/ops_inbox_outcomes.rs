//! Wave 5 GraphQL operations owned by the `graphql-inbox-outcomes` worker:
//! - Inbox: `GetConversationsQuery`, `UpdateConversationParticipants`,
//!   `GetConversationMessagesQuery`, `ReplyConversationQuery`, `GetUserInboxLabels`
//! - Learning Outcomes: `LearningOutcomesGroupQuery` (both `Management.js` child-groups
//!   and `Outcomes.js` find-groups variants), `SearchGroupOutcomesQuery`,
//!   `GroupDetailWithSearchQuery`
//! - Rubrics: `CourseRubricsQuery`, `SharedCourseRubricQuery`, `RubricQuery`

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::PgPool;
use canvas_db::graphql_inbox_outcomes as gio;
use canvas_db::graphql_rows as gdb;
use canvas_db::inbox_store::{
    self, AccountBrief, ConversationParticipantRow, ConversationRow, ConversationScope,
    FilterMode, UserBrief,
};
use canvas_db::outcomes_rubrics_rows::{self as or_db, LearningOutcomeGroupRow};
use canvas_db::outcomes_rubrics_writes::{self as or_writes, RubricFullRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::{OutcomesRubricsScope, load as load_or_facts};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_relay_id, opt_iso8601_utc, paginate_connection,
    parse_relay_or_legacy_id, var_bool, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome};

// ============================================================================
// Canonical query documents (plain + Apollo `addTypename` variants)
// ============================================================================

const DOC_GET_CONVERSATIONS_PLAIN: &str = r#"
  query GetConversationsQuery(
    $userID: ID!
    $filter: [String!]
    $scope: String = ""
    $afterConversation: String
    $showHorizonConversations: Boolean = false
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        _id
        id
        conversationsConnection(
          scope: $scope
          filter: $filter
          first: 20
          after: $afterConversation
          showHorizonConversations: $showHorizonConversations
        ) {
          nodes {
            _id
            id
            label
            workflowState
            conversation {
              _id
              id
              subject
              isPrivate
              canReply
              conversationMessagesCount
              conversationParticipantsConnection(first: 10) {
                nodes {
                  user {
                    shortName
                  }
                }
              }
              conversationMessagesConnection(first: 1) {
                nodes {
                  id
                  body
                  createdAt
                  author {
                    id
                    _id
                    name
                    shortName
                  }
                }
              }
            }
          }
          pageInfo {
            ...InboxPageInfo
          }
        }
      }
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_GET_CONVERSATIONS_APOLLO: &str = r#"
  query GetConversationsQuery(
    $userID: ID!
    $filter: [String!]
    $scope: String = ""
    $afterConversation: String
    $showHorizonConversations: Boolean = false
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        _id
        id
        conversationsConnection(
          scope: $scope
          filter: $filter
          first: 20
          after: $afterConversation
          showHorizonConversations: $showHorizonConversations
        ) {
          nodes {
            _id
            id
            label
            workflowState
            conversation {
              _id
              id
              subject
              isPrivate
              canReply
              conversationMessagesCount
              conversationParticipantsConnection(first: 10) {
                nodes {
                  user {
                    shortName
                    __typename
                  }
                  __typename
                }
                __typename
              }
              conversationMessagesConnection(first: 1) {
                nodes {
                  id
                  body
                  createdAt
                  author {
                    id
                    _id
                    name
                    shortName
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            ...InboxPageInfo
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

const DOC_GET_CONVERSATION_MESSAGES_PLAIN: &str = r#"
  query GetConversationMessagesQuery($conversationID: ID!, $afterMessage: String) {
    legacyNode(_id: $conversationID, type: Conversation) {
      ... on Conversation {
        ...InboxConversation
        canReply
        conversationMessagesConnection(first: 20, after: $afterMessage) {
          nodes {
            ...InboxConversationMessage
          }
          pageInfo {
            ...InboxPageInfo
          }
        }
        contextName
      }
    }
  }
  fragment InboxConversation on Conversation {
    _id
    id
    contextId
    contextType
    contextName
    contextAssetString
    subject
    canReply
    isPrivate
    conversationParticipantsConnection {
      nodes {
        ...InboxConversationParticipant
      }
    }
  }
  fragment InboxConversationParticipant on ConversationParticipant {
    _id
    id
    label
    user {
      ...InboxUser
    }
    workflowState
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
  }
  fragment InboxConversationMessage on ConversationMessage {
    _id
    id
    createdAt
    body
    attachments {
      ...InboxAttachment
    }
    author {
      ...InboxUser
    }
    mediaComment {
      ...InboxMediaComment
    }
    recipients {
      ...InboxUser
    }
  }
  fragment InboxAttachment on File {
    _id
    displayName
    id
    mimeClass
    url
    thumbnailUrl
  }
  fragment InboxMediaComment on MediaObject {
    _id
    id
    title
    canAddCaptions
    mediaSources {
      ...InboxMediaSource
    }
    mediaTracks {
      ...InboxMediaTrack
    }
  }
  fragment InboxMediaSource on MediaSource {
    type: contentType
    src: url
    height
    width
    bitrate
  }
  fragment InboxMediaTrack on MediaTrack {
    _id
    content
    locale
    kind
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_GET_CONVERSATION_MESSAGES_APOLLO: &str = r#"
  query GetConversationMessagesQuery($conversationID: ID!, $afterMessage: String) {
    legacyNode(_id: $conversationID, type: Conversation) {
      ... on Conversation {
        ...InboxConversation
        canReply
        conversationMessagesConnection(first: 20, after: $afterMessage) {
          nodes {
            ...InboxConversationMessage
            __typename
          }
          pageInfo {
            ...InboxPageInfo
            __typename
          }
          __typename
        }
        contextName
        __typename
      }
      __typename
    }
  }
  fragment InboxConversation on Conversation {
    _id
    id
    contextId
    contextType
    contextName
    contextAssetString
    subject
    canReply
    isPrivate
    conversationParticipantsConnection {
      nodes {
        ...InboxConversationParticipant
        __typename
      }
      __typename
    }
    __typename
  }
  fragment InboxConversationParticipant on ConversationParticipant {
    _id
    id
    label
    user {
      ...InboxUser
      __typename
    }
    workflowState
    __typename
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
    __typename
  }
  fragment InboxConversationMessage on ConversationMessage {
    _id
    id
    createdAt
    body
    attachments {
      ...InboxAttachment
      __typename
    }
    author {
      ...InboxUser
      __typename
    }
    mediaComment {
      ...InboxMediaComment
      __typename
    }
    recipients {
      ...InboxUser
      __typename
    }
    __typename
  }
  fragment InboxAttachment on File {
    _id
    displayName
    id
    mimeClass
    url
    thumbnailUrl
    __typename
  }
  fragment InboxMediaComment on MediaObject {
    _id
    id
    title
    canAddCaptions
    mediaSources {
      ...InboxMediaSource
      __typename
    }
    mediaTracks {
      ...InboxMediaTrack
      __typename
    }
    __typename
  }
  fragment InboxMediaSource on MediaSource {
    type: contentType
    src: url
    height
    width
    bitrate
    __typename
  }
  fragment InboxMediaTrack on MediaTrack {
    _id
    content
    locale
    kind
    __typename
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

const DOC_REPLY_CONVERSATION_PLAIN: &str = r#"
  query ReplyConversationQuery(
    $conversationID: ID!
    $participants: [ID!]
    $createdBefore: DateTime
    $first: Int
  ) {
    legacyNode(_id: $conversationID, type: Conversation) {
      ... on Conversation {
        id
        _id
        contextName
        contextAssetString
        contextType
        subject
        conversationMessagesConnection(
          participants: $participants
          createdBefore: $createdBefore
          first: $first
        ) {
          nodes {
            ...InboxConversationMessage
          }
        }
      }
    }
  }
  fragment InboxConversationMessage on ConversationMessage {
    _id
    id
    createdAt
    body
    attachments {
      ...InboxAttachment
    }
    author {
      ...InboxUser
    }
    mediaComment {
      ...InboxMediaComment
    }
    recipients {
      ...InboxUser
    }
  }
  fragment InboxAttachment on File {
    _id
    displayName
    id
    mimeClass
    url
    thumbnailUrl
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
  }
  fragment InboxMediaComment on MediaObject {
    _id
    id
    title
    canAddCaptions
    mediaSources {
      ...InboxMediaSource
    }
    mediaTracks {
      ...InboxMediaTrack
    }
  }
  fragment InboxMediaSource on MediaSource {
    type: contentType
    src: url
    height
    width
    bitrate
  }
  fragment InboxMediaTrack on MediaTrack {
    _id
    content
    locale
    kind
  }
"#;

const DOC_REPLY_CONVERSATION_APOLLO: &str = r#"
  query ReplyConversationQuery(
    $conversationID: ID!
    $participants: [ID!]
    $createdBefore: DateTime
    $first: Int
  ) {
    legacyNode(_id: $conversationID, type: Conversation) {
      ... on Conversation {
        id
        _id
        contextName
        contextAssetString
        contextType
        subject
        conversationMessagesConnection(
          participants: $participants
          createdBefore: $createdBefore
          first: $first
        ) {
          nodes {
            ...InboxConversationMessage
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxConversationMessage on ConversationMessage {
    _id
    id
    createdAt
    body
    attachments {
      ...InboxAttachment
      __typename
    }
    author {
      ...InboxUser
      __typename
    }
    mediaComment {
      ...InboxMediaComment
      __typename
    }
    recipients {
      ...InboxUser
      __typename
    }
    __typename
  }
  fragment InboxAttachment on File {
    _id
    displayName
    id
    mimeClass
    url
    thumbnailUrl
    __typename
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
    __typename
  }
  fragment InboxMediaComment on MediaObject {
    _id
    id
    title
    canAddCaptions
    mediaSources {
      ...InboxMediaSource
      __typename
    }
    mediaTracks {
      ...InboxMediaTrack
      __typename
    }
    __typename
  }
  fragment InboxMediaSource on MediaSource {
    type: contentType
    src: url
    height
    width
    bitrate
    __typename
  }
  fragment InboxMediaTrack on MediaTrack {
    _id
    content
    locale
    kind
    __typename
  }
"#;

const DOC_UPDATE_CONVERSATION_PARTICIPANTS_PLAIN: &str = r#"
  mutation UpdateConversationParticipants(
    $conversationIds: [ID!]!
    $starred: Boolean
    $subscribed: Boolean
    $workflowState: String
  ) {
    updateConversationParticipants(
      input: {
        conversationIds: $conversationIds
        starred: $starred
        subscribed: $subscribed
        workflowState: $workflowState
      }
    ) {
      conversationParticipants {
        ...InboxConversationParticipant
      }
      errors {
        message
      }
    }
  }
  fragment InboxConversationParticipant on ConversationParticipant {
    _id
    id
    label
    user {
      ...InboxUser
    }
    workflowState
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
  }
"#;

const DOC_UPDATE_CONVERSATION_PARTICIPANTS_APOLLO: &str = r#"
  mutation UpdateConversationParticipants(
    $conversationIds: [ID!]!
    $starred: Boolean
    $subscribed: Boolean
    $workflowState: String
  ) {
    updateConversationParticipants(
      input: {
        conversationIds: $conversationIds
        starred: $starred
        subscribed: $subscribed
        workflowState: $workflowState
      }
    ) {
      conversationParticipants {
        ...InboxConversationParticipant
        __typename
      }
      errors {
        message
        __typename
      }
      __typename
    }
  }
  fragment InboxConversationParticipant on ConversationParticipant {
    _id
    id
    label
    user {
      ...InboxUser
      __typename
    }
    workflowState
    __typename
  }
  fragment InboxUser on User {
    _id
    id
    avatarUrl
    pronouns
    name
    shortName
    __typename
  }
"#;

const DOC_GET_USER_INBOX_LABELS_PLAIN: &str = r#"
  query GetUserInboxLabels($userID: ID!) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        inboxLabels
      }
    }
  }
"#;

const DOC_GET_USER_INBOX_LABELS_APOLLO: &str = r#"
  query GetUserInboxLabels($userID: ID!) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        inboxLabels
        __typename
      }
      __typename
    }
  }
"#;

// Learning Outcomes: CHILD_GROUPS_QUERY (ui/shared/outcomes/graphql/Management.js)
const DOC_OUTCOMES_CHILD_GROUPS_PLAIN: &str = r#"
  query LearningOutcomesGroupQuery($id: ID!, $type: NodeType!, $childGroupsCursor: String) {
    context: legacyNode(type: $type, _id: $id) {
      ... on Account {
        _id
        rootOutcomeGroup {
          ...GroupFragment
          ...ChildGroupsFragment
        }
      }
      ... on Course {
        _id
        rootOutcomeGroup {
          ...GroupFragment
          ...ChildGroupsFragment
        }
      }
      ... on LearningOutcomeGroup {
        _id
        title
        parentOutcomeGroup {
          _id
          title
        }
        ...ChildGroupsFragment
      }
    }
  }
  fragment GroupFragment on LearningOutcomeGroup {
    _id
    title
  }
  fragment ChildGroupsFragment on LearningOutcomeGroup {
    childGroups (after: $childGroupsCursor) {
      nodes {
        ...GroupFragment
      }
      ...PageInfoFragment
    }
  }
  fragment PageInfoFragment on LearningOutcomeGroupConnection {
    pageInfo {
      endCursor
      hasNextPage
    }
  }
"#;

const DOC_OUTCOMES_CHILD_GROUPS_APOLLO: &str = r#"
  query LearningOutcomesGroupQuery($id: ID!, $type: NodeType!, $childGroupsCursor: String) {
    context: legacyNode(type: $type, _id: $id) {
      ... on Account {
        _id
        rootOutcomeGroup {
          ...GroupFragment
          ...ChildGroupsFragment
          __typename
        }
        __typename
      }
      ... on Course {
        _id
        rootOutcomeGroup {
          ...GroupFragment
          ...ChildGroupsFragment
          __typename
        }
        __typename
      }
      ... on LearningOutcomeGroup {
        _id
        title
        parentOutcomeGroup {
          _id
          title
          __typename
        }
        ...ChildGroupsFragment
        __typename
      }
      __typename
    }
  }
  fragment GroupFragment on LearningOutcomeGroup {
    _id
    title
    __typename
  }
  fragment ChildGroupsFragment on LearningOutcomeGroup {
    childGroups(after: $childGroupsCursor) {
      nodes {
        ...GroupFragment
        __typename
      }
      ...PageInfoFragment
      __typename
    }
    __typename
  }
  fragment PageInfoFragment on LearningOutcomeGroupConnection {
    pageInfo {
      endCursor
      hasNextPage
      __typename
    }
    __typename
  }
"#;

// Learning Outcomes: FIND_GROUPS_QUERY (ui/shared/outcomes/graphql/Outcomes.js)
const DOC_OUTCOMES_FIND_GROUPS_PLAIN: &str = r#"
  query LearningOutcomesGroupQuery(
    $id: ID!
    $type: NodeType!
    $rootGroupId: ID!
    $includeGlobalRootGroup: Boolean!
    $parentAccountsCursor: String
  ) {
    context: legacyNode(type: $type, _id: $id) {
      ... on Account {
        _id
        ...ParentAccountsFragment
      }
      ... on Course {
        _id
        account {
          rootOutcomeGroup {
            _id
            title
          }
          ...ParentAccountsFragment
        }
      }
    }
    globalRootGroup: learningOutcomeGroup(id: $rootGroupId) @include(if: $includeGlobalRootGroup) {
      _id
    }
  }
  fragment ParentAccountsFragment on Account {
    parentAccountsConnection(after: $parentAccountsCursor) {
      nodes {
        rootOutcomeGroup {
          _id
          title
        }
      }
      pageInfo {
        endCursor
        hasNextPage
      }
    }
  }
"#;

const DOC_OUTCOMES_FIND_GROUPS_APOLLO: &str = r#"
  query LearningOutcomesGroupQuery(
    $id: ID!
    $type: NodeType!
    $rootGroupId: ID!
    $includeGlobalRootGroup: Boolean!
    $parentAccountsCursor: String
  ) {
    context: legacyNode(type: $type, _id: $id) {
      ... on Account {
        _id
        ...ParentAccountsFragment
        __typename
      }
      ... on Course {
        _id
        account {
          rootOutcomeGroup {
            _id
            title
            __typename
          }
          ...ParentAccountsFragment
          __typename
        }
        __typename
      }
      __typename
    }
    globalRootGroup: learningOutcomeGroup(id: $rootGroupId) @include(if: $includeGlobalRootGroup) {
      _id
      __typename
    }
  }
  fragment ParentAccountsFragment on Account {
    parentAccountsConnection(after: $parentAccountsCursor) {
      nodes {
        rootOutcomeGroup {
          _id
          title
          __typename
        }
        __typename
      }
      pageInfo {
        endCursor
        hasNextPage
        __typename
      }
      __typename
    }
    __typename
  }
"#;

const DOC_SEARCH_GROUP_OUTCOMES_PLAIN: &str = r#"
  query SearchGroupOutcomesQuery(
    $id: ID!
    $outcomesCursor: String
    $outcomesContextId: ID!
    $outcomesContextType: String!
    $searchQuery: String
    $targetGroupId: ID
  ) {
    group: legacyNode(type: LearningOutcomeGroup, _id: $id) {
      ... on LearningOutcomeGroup {
        _id
        description
        title
        outcomesCount(searchQuery: $searchQuery)
        notImportedOutcomesCount(targetGroupId: $targetGroupId)
        outcomes(searchQuery: $searchQuery, first: 10, after: $outcomesCursor) {
          pageInfo {
            hasNextPage
            endCursor
          }
          edges {
            canUnlink
            _id
            node {
              ... on LearningOutcome {
                _id
                description
                title
                displayName
                calculationMethod
                calculationInt
                masteryPoints
                ratings {
                  description
                  points
                }
                canEdit
                canArchive(contextId: $outcomesContextId, contextType: $outcomesContextType)
                contextType
                contextId
                friendlyDescription(
                  contextId: $outcomesContextId
                  contextType: $outcomesContextType
                ) {
                  _id
                  description
                }
              }
            }
            group {
              _id
              title
            }
          }
        }
      }
    }
  }
"#;

const DOC_SEARCH_GROUP_OUTCOMES_APOLLO: &str = r#"
  query SearchGroupOutcomesQuery(
    $id: ID!
    $outcomesCursor: String
    $outcomesContextId: ID!
    $outcomesContextType: String!
    $searchQuery: String
    $targetGroupId: ID
  ) {
    group: legacyNode(type: LearningOutcomeGroup, _id: $id) {
      ... on LearningOutcomeGroup {
        _id
        description
        title
        outcomesCount(searchQuery: $searchQuery)
        notImportedOutcomesCount(targetGroupId: $targetGroupId)
        outcomes(searchQuery: $searchQuery, first: 10, after: $outcomesCursor) {
          pageInfo {
            hasNextPage
            endCursor
            __typename
          }
          edges {
            canUnlink
            _id
            node {
              ... on LearningOutcome {
                _id
                description
                title
                displayName
                calculationMethod
                calculationInt
                masteryPoints
                ratings {
                  description
                  points
                  __typename
                }
                canEdit
                canArchive(contextId: $outcomesContextId, contextType: $outcomesContextType)
                contextType
                contextId
                friendlyDescription(
                  contextId: $outcomesContextId
                  contextType: $outcomesContextType
                ) {
                  _id
                  description
                  __typename
                }
                __typename
              }
              __typename
            }
            group {
              _id
              title
              __typename
            }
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

const DOC_GROUP_DETAIL_WITH_SEARCH_PLAIN: &str = r#"
  query GroupDetailWithSearchQuery(
    $id: ID!
    $outcomesContextId: ID!
    $outcomesContextType: String!
    $outcomeIsImported: Boolean!
    $searchQuery: String
    $outcomesCursor: String
    $targetGroupId: ID
  ) {
    group: legacyNode(type: LearningOutcomeGroup, _id: $id) {
      ... on LearningOutcomeGroup {
        _id
        title
        contextType
        contextId
        outcomesCount(searchQuery: $searchQuery)
        notImportedOutcomesCount(targetGroupId: $targetGroupId)
        outcomes(searchQuery: $searchQuery, first: 10, after: $outcomesCursor) {
          pageInfo {
            hasNextPage
            endCursor
          }
          edges {
            _id
            node {
              ... on LearningOutcome {
                _id
                description
                title
                calculationMethod
                calculationInt
                masteryPoints
                ratings {
                  description
                  points
                }
                isImported(
                  targetContextType: $outcomesContextType
                  targetContextId: $outcomesContextId
                ) @include(if: $outcomeIsImported)
                friendlyDescription(
                  contextId: $outcomesContextId
                  contextType: $outcomesContextType
                ) {
                  _id
                  description
                }
              }
            }
          }
        }
      }
    }
  }
"#;

const DOC_GROUP_DETAIL_WITH_SEARCH_APOLLO: &str = r#"
  query GroupDetailWithSearchQuery(
    $id: ID!
    $outcomesContextId: ID!
    $outcomesContextType: String!
    $outcomeIsImported: Boolean!
    $searchQuery: String
    $outcomesCursor: String
    $targetGroupId: ID
  ) {
    group: legacyNode(type: LearningOutcomeGroup, _id: $id) {
      ... on LearningOutcomeGroup {
        _id
        title
        contextType
        contextId
        outcomesCount(searchQuery: $searchQuery)
        notImportedOutcomesCount(targetGroupId: $targetGroupId)
        outcomes(searchQuery: $searchQuery, first: 10, after: $outcomesCursor) {
          pageInfo {
            hasNextPage
            endCursor
            __typename
          }
          edges {
            _id
            node {
              ... on LearningOutcome {
                _id
                description
                title
                calculationMethod
                calculationInt
                masteryPoints
                ratings {
                  description
                  points
                  __typename
                }
                isImported(
                  targetContextType: $outcomesContextType
                  targetContextId: $outcomesContextId
                ) @include(if: $outcomeIsImported)
                friendlyDescription(
                  contextId: $outcomesContextId
                  contextType: $outcomesContextType
                ) {
                  _id
                  description
                  __typename
                }
                __typename
              }
              __typename
            }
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

const DOC_COURSE_RUBRICS_PLAIN: &str = r#"
  query CourseRubricsQuery($courseId: ID!, $after: String) {
    course(id: $courseId) {
      rubricsConnection(first: 100, after: $after) {
        nodes {
          id: _id
          buttonDisplay
          criteriaCount
          criteria {
            id: _id
            ratings {
              description
              longDescription
              points
              id: _id
            }
            points
            longDescription
            description
            ignoreForScoring
            learningOutcomeId
            criterionUseRange
          }
          hasRubricAssociations
          hidePoints
          freeFormCriterionComments
          pointsPossible
          ratingOrder
          title
          workflowState
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_COURSE_RUBRICS_APOLLO: &str = r#"
  query CourseRubricsQuery($courseId: ID!, $after: String) {
    course(id: $courseId) {
      rubricsConnection(first: 100, after: $after) {
        nodes {
          id: _id
          buttonDisplay
          criteriaCount
          criteria {
            id: _id
            ratings {
              description
              longDescription
              points
              id: _id
              __typename
            }
            points
            longDescription
            description
            ignoreForScoring
            learningOutcomeId
            criterionUseRange
            __typename
          }
          hasRubricAssociations
          hidePoints
          freeFormCriterionComments
          pointsPossible
          ratingOrder
          title
          workflowState
          __typename
        }
        pageInfo {
          hasNextPage
          endCursor
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_SHARED_COURSE_RUBRIC_PLAIN: &str = r#"
  query SharedCourseRubricQuery($courseId: ID!, $rubricId: ID!) {
    course(id: $courseId) {
      rubricsConnection(id: $rubricId) {
        nodes {
          ...RubricFormRubric
        }
      }
    }
  }
  fragment RubricFormRubric on Rubric {
    id: _id
    title
    hasRubricAssociations
    rubricAssociationForContext {
      associationId
      associationType
      hidePoints
      hideScoreTotal
      hideOutcomeResults
      id: _id
      useForGrading
    }
    buttonDisplay
    ratingOrder
    freeFormCriterionComments
    workflowState
    pointsPossible
    unassessed
    canUpdateRubric
    criteria {
      id: _id
      ratings {
        description
        longDescription
        points
        id: _id
      }
      outcome {
        displayName
        title
      }
      learningOutcomeId
      ignoreForScoring
      masteryPoints
      points
      longDescription
      description
      criterionUseRange
    }
  }
"#;

const DOC_SHARED_COURSE_RUBRIC_APOLLO: &str = r#"
  query SharedCourseRubricQuery($courseId: ID!, $rubricId: ID!) {
    course(id: $courseId) {
      rubricsConnection(id: $rubricId) {
        nodes {
          ...RubricFormRubric
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment RubricFormRubric on Rubric {
    id: _id
    title
    hasRubricAssociations
    rubricAssociationForContext {
      associationId
      associationType
      hidePoints
      hideScoreTotal
      hideOutcomeResults
      id: _id
      useForGrading
      __typename
    }
    buttonDisplay
    ratingOrder
    freeFormCriterionComments
    workflowState
    pointsPossible
    unassessed
    canUpdateRubric
    criteria {
      id: _id
      ratings {
        description
        longDescription
        points
        id: _id
        __typename
      }
      outcome {
        displayName
        title
        __typename
      }
      learningOutcomeId
      ignoreForScoring
      masteryPoints
      points
      longDescription
      description
      criterionUseRange
      __typename
    }
    __typename
  }
"#;

const DOC_RUBRIC_PREVIEW_PLAIN: &str = r#"
  query RubricQuery($id: ID!) {
    rubric(id: $id) {
      buttonDisplay
      criteria {
        id: _id
        ratings {
          description
          longDescription
          points
          id: _id
        }
        points
        longDescription
        description
        criterionUseRange
        learningOutcomeId
        ignoreForScoring
        masteryPoints
        outcome {
          displayName
          title
        }
      }
      hidePoints
      title
      ratingOrder
      freeFormCriterionComments
    }
  }
"#;

const DOC_RUBRIC_PREVIEW_APOLLO: &str = r#"
  query RubricQuery($id: ID!) {
    rubric(id: $id) {
      buttonDisplay
      criteria {
        id: _id
        ratings {
          description
          longDescription
          points
          id: _id
          __typename
        }
        points
        longDescription
        description
        criterionUseRange
        learningOutcomeId
        ignoreForScoring
        masteryPoints
        outcome {
          displayName
          title
          __typename
        }
        __typename
      }
      hidePoints
      title
      ratingOrder
      freeFormCriterionComments
      __typename
    }
  }
"#;

const DOC_COURSE_PROFICIENCY_RATINGS_PLAIN: &str = r#"
  query GetCourseProficiencyRatings($courseID: ID!, $cursor: String) {
    course(id: $courseID) {
      outcomeProficiency {
        proficiencyRatingsConnection (after: $cursor) {
          pageInfo {
            endCursor
            hasNextPage
          }
          nodes {
            ...ProficiencyRating
          }
        }
      }
    }
  }
  fragment ProficiencyRating on ProficiencyRating {
    _id
    color
    description
    mastery
    points
  }
"#;

const DOC_COURSE_PROFICIENCY_RATINGS_APOLLO: &str = r#"
  query GetCourseProficiencyRatings($courseID: ID!, $cursor: String) {
    course(id: $courseID) {
      outcomeProficiency {
        proficiencyRatingsConnection(after: $cursor) {
          pageInfo {
            endCursor
            hasNextPage
            __typename
          }
          nodes {
            ...ProficiencyRating
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment ProficiencyRating on ProficiencyRating {
    _id
    color
    description
    mastery
    points
    __typename
  }
"#;

// Inbox: GetAddressBookRecipientsWithCommonCourses (ui/features/inbox/graphql/Queries.js)
const DOC_ADDR_COMMON_NO_SIS_PLAIN: &str = r#"
  query GetAddressBookRecipientsWithCommonCourses(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              userCount
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: false)
              commonCoursesConnection {
                nodes {
                  _id
                  id
                  state
                  type
                  course {
                    name
                    id
                    _id
                  }
                }
              }
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                  }
                }
              }
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
        }
      }
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_ADDR_COMMON_NO_SIS_APOLLO: &str = r#"
  query GetAddressBookRecipientsWithCommonCourses(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              userCount
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: false)
              commonCoursesConnection {
                nodes {
                  _id
                  id
                  state
                  type
                  course {
                    name
                    id
                    _id
                    __typename
                  }
                  __typename
                }
                __typename
              }
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

const DOC_ADDR_COMMON_SIS_PLAIN: &str = r#"
  query GetAddressBookRecipientsWithCommonCourses(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              userCount
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: true)
              commonCoursesConnection {
                nodes {
                  _id
                  id
                  state
                  type
                  course {
                    name
                    id
                    _id
                  }
                }
              }
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                  }
                }
              }
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
        }
      }
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_ADDR_COMMON_SIS_APOLLO: &str = r#"
  query GetAddressBookRecipientsWithCommonCourses(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              userCount
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: true)
              commonCoursesConnection {
                nodes {
                  _id
                  id
                  state
                  type
                  course {
                    name
                    id
                    _id
                    __typename
                  }
                  __typename
                }
                __typename
              }
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

// Inbox: GetInboxAddressBookRecipients (ui/features/inbox/graphql/Queries.js)
const DOC_ADDR_PLAIN_NO_SIS: &str = r#"
  query GetInboxAddressBookRecipients(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: false)
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                  }
                }
              }
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
        }
      }
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_ADDR_APOLLO_NO_SIS: &str = r#"
  query GetInboxAddressBookRecipients(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: false)
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

const DOC_ADDR_PLAIN_SIS: &str = r#"
  query GetInboxAddressBookRecipients(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: true)
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                  }
                }
              }
            }
            pageInfo {
              ...InboxPageInfo
            }
          }
        }
      }
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
  }
"#;

const DOC_ADDR_APOLLO_SIS: &str = r#"
  query GetInboxAddressBookRecipients(
    $userID: ID!
    $context: String
    $search: String
    $afterUser: String
    $afterContext: String
    $courseContextCode: String!
  ) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        recipients(context: $context, search: $search) {
          sendMessagesAll
          contextsConnection(first: 20, after: $afterContext) {
            nodes {
              id
              name
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          usersConnection(first: 20, after: $afterUser) {
            nodes {
              _id
              id
              name
              shortName
              pronouns
              sisId @include(if: true)
              observerEnrollmentsConnection(contextCode: $courseContextCode) {
                nodes {
                  associatedUser {
                    _id
                    name
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            pageInfo {
              ...InboxPageInfo
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxPageInfo on PageInfo {
    endCursor
    hasNextPage
    __typename
  }
"#;

// Inbox: GetTotalRecipients (ui/features/inbox/graphql/Queries.js)
const DOC_TOTAL_RECIPIENTS_PLAIN: &str = r#"
  query GetTotalRecipients($userID: ID!, $context: String) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        totalRecipients(context: $context)
      }
    }
  }
"#;

const DOC_TOTAL_RECIPIENTS_APOLLO: &str = r#"
  query GetTotalRecipients($userID: ID!, $context: String) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        totalRecipients(context: $context)
        __typename
      }
      __typename
    }
  }
"#;

struct Hashes {
    get_conversations_plain: String,
    get_conversations_apollo: String,
    get_conv_messages_plain: String,
    get_conv_messages_apollo: String,
    reply_conv_plain: String,
    reply_conv_apollo: String,
    update_conv_parts_plain: String,
    update_conv_parts_apollo: String,
    user_inbox_labels_plain: String,
    user_inbox_labels_apollo: String,
    outcomes_child_groups_plain: String,
    outcomes_child_groups_apollo: String,
    outcomes_find_groups_plain: String,
    outcomes_find_groups_apollo: String,
    search_group_outcomes_plain: String,
    search_group_outcomes_apollo: String,
    group_detail_search_plain: String,
    group_detail_search_apollo: String,
    course_rubrics_plain: String,
    course_rubrics_apollo: String,
    shared_course_rubric_plain: String,
    shared_course_rubric_apollo: String,
    rubric_preview_plain: String,
    rubric_preview_apollo: String,
    course_proficiency_plain: String,
    course_proficiency_apollo: String,
    addr_common_no_sis_plain: String,
    addr_common_no_sis_apollo: String,
    addr_common_sis_plain: String,
    addr_common_sis_apollo: String,
    addr_plain_no_sis: String,
    addr_apollo_no_sis: String,
    addr_plain_sis: String,
    addr_apollo_sis: String,
    total_recipients_plain: String,
    total_recipients_apollo: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        get_conversations_plain: doc_hash(DOC_GET_CONVERSATIONS_PLAIN),
        get_conversations_apollo: doc_hash(DOC_GET_CONVERSATIONS_APOLLO),
        get_conv_messages_plain: doc_hash(DOC_GET_CONVERSATION_MESSAGES_PLAIN),
        get_conv_messages_apollo: doc_hash(DOC_GET_CONVERSATION_MESSAGES_APOLLO),
        reply_conv_plain: doc_hash(DOC_REPLY_CONVERSATION_PLAIN),
        reply_conv_apollo: doc_hash(DOC_REPLY_CONVERSATION_APOLLO),
        update_conv_parts_plain: doc_hash(DOC_UPDATE_CONVERSATION_PARTICIPANTS_PLAIN),
        update_conv_parts_apollo: doc_hash(DOC_UPDATE_CONVERSATION_PARTICIPANTS_APOLLO),
        user_inbox_labels_plain: doc_hash(DOC_GET_USER_INBOX_LABELS_PLAIN),
        user_inbox_labels_apollo: doc_hash(DOC_GET_USER_INBOX_LABELS_APOLLO),
        outcomes_child_groups_plain: doc_hash(DOC_OUTCOMES_CHILD_GROUPS_PLAIN),
        outcomes_child_groups_apollo: doc_hash(DOC_OUTCOMES_CHILD_GROUPS_APOLLO),
        outcomes_find_groups_plain: doc_hash(DOC_OUTCOMES_FIND_GROUPS_PLAIN),
        outcomes_find_groups_apollo: doc_hash(DOC_OUTCOMES_FIND_GROUPS_APOLLO),
        search_group_outcomes_plain: doc_hash(DOC_SEARCH_GROUP_OUTCOMES_PLAIN),
        search_group_outcomes_apollo: doc_hash(DOC_SEARCH_GROUP_OUTCOMES_APOLLO),
        group_detail_search_plain: doc_hash(DOC_GROUP_DETAIL_WITH_SEARCH_PLAIN),
        group_detail_search_apollo: doc_hash(DOC_GROUP_DETAIL_WITH_SEARCH_APOLLO),
        course_rubrics_plain: doc_hash(DOC_COURSE_RUBRICS_PLAIN),
        course_rubrics_apollo: doc_hash(DOC_COURSE_RUBRICS_APOLLO),
        shared_course_rubric_plain: doc_hash(DOC_SHARED_COURSE_RUBRIC_PLAIN),
        shared_course_rubric_apollo: doc_hash(DOC_SHARED_COURSE_RUBRIC_APOLLO),
        rubric_preview_plain: doc_hash(DOC_RUBRIC_PREVIEW_PLAIN),
        rubric_preview_apollo: doc_hash(DOC_RUBRIC_PREVIEW_APOLLO),
        course_proficiency_plain: doc_hash(DOC_COURSE_PROFICIENCY_RATINGS_PLAIN),
        course_proficiency_apollo: doc_hash(DOC_COURSE_PROFICIENCY_RATINGS_APOLLO),
        addr_common_no_sis_plain: doc_hash(DOC_ADDR_COMMON_NO_SIS_PLAIN),
        addr_common_no_sis_apollo: doc_hash(DOC_ADDR_COMMON_NO_SIS_APOLLO),
        addr_common_sis_plain: doc_hash(DOC_ADDR_COMMON_SIS_PLAIN),
        addr_common_sis_apollo: doc_hash(DOC_ADDR_COMMON_SIS_APOLLO),
        addr_plain_no_sis: doc_hash(DOC_ADDR_PLAIN_NO_SIS),
        addr_apollo_no_sis: doc_hash(DOC_ADDR_APOLLO_NO_SIS),
        addr_plain_sis: doc_hash(DOC_ADDR_PLAIN_SIS),
        addr_apollo_sis: doc_hash(DOC_ADDR_APOLLO_SIS),
        total_recipients_plain: doc_hash(DOC_TOTAL_RECIPIENTS_PLAIN),
        total_recipients_apollo: doc_hash(DOC_TOTAL_RECIPIENTS_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "GetConversationsQuery" => {
            if req.doc_hash == h.get_conversations_plain {
                Some(get_conversations(req, false).await)
            } else if req.doc_hash == h.get_conversations_apollo {
                Some(get_conversations(req, true).await)
            } else {
                Some(Err(Fallback("graphql: GetConversationsQuery doc mismatch")))
            }
        }
        "GetConversationMessagesQuery" => {
            if req.doc_hash == h.get_conv_messages_plain {
                Some(get_conversation_messages(req, false).await)
            } else if req.doc_hash == h.get_conv_messages_apollo {
                Some(get_conversation_messages(req, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: GetConversationMessagesQuery doc mismatch",
                )))
            }
        }
        "ReplyConversationQuery" => {
            if req.doc_hash == h.reply_conv_plain {
                Some(reply_conversation(req, false).await)
            } else if req.doc_hash == h.reply_conv_apollo {
                Some(reply_conversation(req, true).await)
            } else {
                Some(Err(Fallback("graphql: ReplyConversationQuery doc mismatch")))
            }
        }
        "UpdateConversationParticipants" => {
            if req.doc_hash == h.update_conv_parts_plain {
                Some(update_conversation_participants(req, false).await)
            } else if req.doc_hash == h.update_conv_parts_apollo {
                Some(update_conversation_participants(req, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: UpdateConversationParticipants doc mismatch",
                )))
            }
        }
        "GetUserInboxLabels" => {
            if req.doc_hash == h.user_inbox_labels_plain {
                Some(get_user_inbox_labels(req, false).await)
            } else if req.doc_hash == h.user_inbox_labels_apollo {
                Some(get_user_inbox_labels(req, true).await)
            } else {
                Some(Err(Fallback("graphql: GetUserInboxLabels doc mismatch")))
            }
        }
        "LearningOutcomesGroupQuery" => {
            if req.doc_hash == h.outcomes_child_groups_plain {
                Some(learning_outcomes_child_groups(req, false).await)
            } else if req.doc_hash == h.outcomes_child_groups_apollo {
                Some(learning_outcomes_child_groups(req, true).await)
            } else if req.doc_hash == h.outcomes_find_groups_plain {
                Some(learning_outcomes_find_groups(req, false).await)
            } else if req.doc_hash == h.outcomes_find_groups_apollo {
                Some(learning_outcomes_find_groups(req, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: LearningOutcomesGroupQuery doc mismatch",
                )))
            }
        }
        "SearchGroupOutcomesQuery" => {
            if req.doc_hash == h.search_group_outcomes_plain {
                Some(search_group_outcomes(req, false, false).await)
            } else if req.doc_hash == h.search_group_outcomes_apollo {
                Some(search_group_outcomes(req, true, false).await)
            } else {
                Some(Err(Fallback(
                    "graphql: SearchGroupOutcomesQuery doc mismatch",
                )))
            }
        }
        "GroupDetailWithSearchQuery" => {
            if req.doc_hash == h.group_detail_search_plain {
                Some(search_group_outcomes(req, false, true).await)
            } else if req.doc_hash == h.group_detail_search_apollo {
                Some(search_group_outcomes(req, true, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: GroupDetailWithSearchQuery doc mismatch",
                )))
            }
        }
        "CourseRubricsQuery" => {
            if req.doc_hash == h.course_rubrics_plain {
                Some(course_rubrics(req, false).await)
            } else if req.doc_hash == h.course_rubrics_apollo {
                Some(course_rubrics(req, true).await)
            } else {
                Some(Err(Fallback("graphql: CourseRubricsQuery doc mismatch")))
            }
        }
        "SharedCourseRubricQuery" => {
            if req.doc_hash == h.shared_course_rubric_plain {
                Some(shared_course_rubric(req, false).await)
            } else if req.doc_hash == h.shared_course_rubric_apollo {
                Some(shared_course_rubric(req, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: SharedCourseRubricQuery doc mismatch",
                )))
            }
        }
        "RubricQuery" => {
            if req.doc_hash == h.rubric_preview_plain {
                Some(rubric_preview(req, false).await)
            } else if req.doc_hash == h.rubric_preview_apollo {
                Some(rubric_preview(req, true).await)
            } else {
                Some(Err(Fallback("graphql: RubricQuery doc mismatch")))
            }
        }
        "GetCourseProficiencyRatings" => {
            if req.doc_hash == h.course_proficiency_plain {
                Some(get_course_proficiency_ratings(req, false).await)
            } else if req.doc_hash == h.course_proficiency_apollo {
                Some(get_course_proficiency_ratings(req, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: GetCourseProficiencyRatings doc mismatch",
                )))
            }
        }
        "GetAddressBookRecipientsWithCommonCourses" => {
            if req.doc_hash == h.addr_common_no_sis_plain {
                Some(get_address_book_recipients(req, true, false, false).await)
            } else if req.doc_hash == h.addr_common_no_sis_apollo {
                Some(get_address_book_recipients(req, true, false, true).await)
            } else if req.doc_hash == h.addr_common_sis_plain {
                Some(get_address_book_recipients(req, true, true, false).await)
            } else if req.doc_hash == h.addr_common_sis_apollo {
                Some(get_address_book_recipients(req, true, true, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: GetAddressBookRecipientsWithCommonCourses doc mismatch",
                )))
            }
        }
        "GetInboxAddressBookRecipients" => {
            if req.doc_hash == h.addr_plain_no_sis {
                Some(get_address_book_recipients(req, false, false, false).await)
            } else if req.doc_hash == h.addr_apollo_no_sis {
                Some(get_address_book_recipients(req, false, false, true).await)
            } else if req.doc_hash == h.addr_plain_sis {
                Some(get_address_book_recipients(req, false, true, false).await)
            } else if req.doc_hash == h.addr_apollo_sis {
                Some(get_address_book_recipients(req, false, true, true).await)
            } else {
                Some(Err(Fallback(
                    "graphql: GetInboxAddressBookRecipients doc mismatch",
                )))
            }
        }
        "GetTotalRecipients" => {
            if req.doc_hash == h.total_recipients_plain {
                Some(get_total_recipients(req, false).await)
            } else if req.doc_hash == h.total_recipients_apollo {
                Some(get_total_recipients(req, true).await)
            } else {
                Some(Err(Fallback("graphql: GetTotalRecipients doc mismatch")))
            }
        }
        _ => None,
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

fn add_typename(map: &mut Map<String, Value>, apollo: bool, ty: &str) {
    if apollo {
        map.insert("__typename".into(), Value::String(ty.into()));
    }
}

fn null_field(req: &GqlRequest, field: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(field.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

fn is_utc_tz(tz: Option<&str>) -> bool {
    matches!(tz, None | Some("") | Some("UTC") | Some("Etc/UTC"))
}

async fn ensure_utc_request(req: &GqlRequest) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let user_tz = gdb::user_time_zone(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc_tz(user_tz.as_deref()) {
        return Err(Fallback("graphql: non-UTC user timezone"));
    }
    let root_tz = gio::account_default_time_zone(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc_tz(root_tz.as_deref()) {
        return Err(Fallback("graphql: non-UTC account timezone"));
    }
    Ok(())
}

fn opt_str(s: Option<String>) -> Value {
    match s {
        Some(v) => Value::String(v),
        None => Value::Null,
    }
}

fn user_short_name_val(u: &UserBrief) -> Value {
    match u.short_name.as_deref().or(u.name.as_deref()) {
        Some(s) => Value::String(s.to_string()),
        None => Value::Null,
    }
}

fn user_pronouns_val(u: &UserBrief, can_add_pronouns: bool) -> Value {
    if !can_add_pronouns {
        return Value::Null;
    }
    match u.pronouns.as_deref() {
        Some(p) if !p.is_empty() => Value::String(p.to_string()),
        Some(_) => Value::String(String::new()),
        None => Value::Null,
    }
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:, use_fallback: false)`.
fn user_avatar_url_no_fallback(
    u: &UserBrief,
    origin: &str,
    root: &AccountBrief,
) -> Result<Value, Fallback> {
    let avatars_service_on = root
        .allowed_services
        .as_deref()
        .map_or(true, |s| s.is_empty() || s.contains("avatars"));
    if !avatars_service_on {
        return Ok(Value::Null);
    }
    let settings = Settings::parse(root.settings.as_deref());
    let setting = settings.str("avatars").unwrap_or("enabled");
    if setting == "disabled" {
        return Ok(Value::Null);
    }
    let approved = u.avatar_state.as_deref() == Some("approved");
    let mut url: Option<String> = None;
    if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
        if let Some(img) = u.avatar_image_url.as_deref().filter(|s| !s.is_empty()) {
            if matches!(
                u.avatar_image_source.as_deref(),
                Some("attachment" | "external")
            ) {
                return Err(Fallback("graphql: custom attachment/external user avatar"));
            }
            url = Some(img.to_string());
        }
    }
    if url.is_none()
        && setting == "enabled"
        && u.avatar_image_source.as_deref() == Some("gravatar")
    {
        return Err(Fallback("graphql: gravatar user avatar"));
    }
    match url {
        None => Ok(Value::Null),
        Some(s) if s.is_empty() => Ok(Value::Null),
        Some(s) if s.starts_with("http://") || s.starts_with("https://") => Ok(Value::String(s)),
        Some(s) => Ok(Value::String(format!("{origin}{s}"))),
    }
}

pub(super) fn inbox_user_json(
    u: &UserBrief,
    origin: &str,
    root: &AccountBrief,
    can_add_pronouns: bool,
    apollo: bool,
) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(u.id.to_string()));
    m.insert("id".into(), Value::String(encode_relay_id("User", u.id)));
    m.insert(
        "avatarUrl".into(),
        user_avatar_url_no_fallback(u, origin, root)?,
    );
    m.insert("pronouns".into(), user_pronouns_val(u, can_add_pronouns));
    m.insert("name".into(), opt_str(u.name.clone()));
    m.insert("shortName".into(), user_short_name_val(u));
    add_typename(&mut m, apollo, "User");
    Ok(Value::Object(m))
}

pub(super) fn inbox_participant_json(
    cp_id: i64,
    label: Option<&str>,
    workflow_state: &str,
    user: Option<&UserBrief>,
    origin: &str,
    root: &AccountBrief,
    can_add_pronouns: bool,
    apollo: bool,
) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(cp_id.to_string()));
    m.insert(
        "id".into(),
        Value::String(encode_relay_id("ConversationParticipant", cp_id)),
    );
    m.insert("label".into(), opt_str(label.map(str::to_string)));
    let user_val = match user {
        Some(u) => inbox_user_json(u, origin, root, can_add_pronouns, apollo)?,
        None => Value::Null,
    };
    m.insert("user".into(), user_val);
    m.insert(
        "workflowState".into(),
        Value::String(workflow_state.to_string()),
    );
    add_typename(&mut m, apollo, "ConversationParticipant");
    Ok(Value::Object(m))
}

/// `Conversation#replies_locked_for?(user, audience_ids)` matching `app/models/conversation.rb`.
async fn replies_locked_for(
    call: &Call,
    pool: &PgPool,
    conv: &ConversationRow,
    me: i64,
    audience_ids: &[i64],
    all_participant_ids: &[i64],
) -> Result<bool, Fallback> {
    let Some(ct) = conv.context_type.as_deref() else {
        return Ok(false);
    };
    if ct != "Course" && ct != "Group" {
        return Ok(false);
    }
    let Some(ctx_id) = conv.context_id else {
        return Ok(true);
    };

    let (course_opt, group_opt) = if ct == "Course" {
        let Some(c) = inbox_store::find_course(pool, ctx_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        else {
            return Ok(true);
        };
        (Some(c), None)
    } else {
        let Some(g) = inbox_store::find_group(pool, ctx_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        else {
            return Ok(true);
        };
        let c = if g.context_type == "Course" {
            inbox_store::find_course(pool, g.context_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            None
        };
        (c, Some(g))
    };

    let now = call.ctx.clock.now_naive();

    if let Some(ref course) = course_opt {
        if course.workflow_state == "completed" {
            return Ok(true);
        }
        let my_enrs = inbox_store::user_enrollments_with_course_state(pool, &[me])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let user_roles: Vec<String> = my_enrs
            .iter()
            .filter(|e| {
                e.course_id == course.id
                    && !matches!(
                        e.workflow_state.as_str(),
                        "rejected" | "completed" | "deleted"
                    )
            })
            .map(|e| e.kind.clone())
            .collect();
        let terms = inbox_store::find_enrollment_terms(pool, &[course.enrollment_term_id])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let term = terms.first();
        let overrides = inbox_store::term_date_overrides(pool, &[course.enrollment_term_id])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;

        let soft_concluded = |role: &str| -> bool {
            if course.restrict_enrollments_to_course_dates == Some(true) {
                if let Some(end) = course.conclude_at {
                    return end < now;
                }
            }
            let ov_end = overrides
                .iter()
                .find(|o| o.enrollment_type == role)
                .and_then(|o| o.end_at);
            let end = ov_end.or_else(|| term.and_then(|t| t.end_at));
            end.is_some_and(|t| t < now)
        };
        let has_non_concluded_enrollment =
            !user_roles.is_empty() && user_roles.iter().any(|r| !soft_concluded(r));

        let sections = inbox_store::sections_for_courses(pool, &[course.id])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let my_sec_ids: HashSet<i64> = my_enrs
            .iter()
            .filter(|e| {
                e.course_id == course.id
                    && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            })
            .map(|e| e.course_section_id)
            .collect();
        let limited = !my_sec_ids.is_empty()
            && my_enrs
                .iter()
                .filter(|e| {
                    e.course_id == course.id
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
                .all(|e| e.limit_privileges_to_course_section);
        let has_non_concluded_section = sections.iter().any(|s| {
            let visible = !limited || my_sec_ids.contains(&s.id);
            let concluded = s.restrict_enrollments_to_section_dates == Some(true)
                && s.end_at.is_some_and(|e| e < now);
            visible && !concluded
        });
        if !has_non_concluded_enrollment && !has_non_concluded_section {
            return Ok(true);
        }

        let admins = inbox_store::course_active_admin_user_ids(pool, course.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let admin_set: HashSet<i64> = admins.into_iter().collect();
        if audience_ids.iter().any(|uid| admin_set.contains(uid)) {
            return Ok(false);
        }

        let observed = inbox_store::observed_student_ids_in_course(pool, me, course.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if !observed.is_empty() {
            let obs_set: HashSet<i64> = observed.into_iter().collect();
            let all_observed = all_participant_ids
                .iter()
                .filter(|&&uid| uid != me)
                .all(|uid| obs_set.contains(uid));
            if all_observed {
                return Ok(false);
            }
        }
    }

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(|_| Fallback("graphql: site_admin lookup"))?
        .ok_or(Fallback("graphql: no site admin"))?
        .id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![
            AccountId(site_admin),
            AccountId(call.ctx.domain_root_account.id),
        ],
        courses: course_opt.iter().map(|c| CourseId(c.id)).collect(),
        groups: group_opt.iter().map(|g| g.id).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let can_send = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            if let Some(ref g) = group_opt {
                facts.group_facts.groups.get(&g.id).is_some_and(|gr| {
                    p.grants(gr, Some(UserId(me)), "send_messages")
                        || p.grants(gr, Some(UserId(me)), "send_messages_all")
                })
            } else if let Some(ref c) = course_opt {
                facts.courses.get(&CourseId(c.id)).is_some_and(|cr| {
                    p.grants(cr, Some(UserId(me)), "send_messages")
                        || p.grants(cr, Some(UserId(me)), "send_messages_all")
                })
            } else {
                false
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    Ok(!can_send)
}

/// `ConversationType#context_name` & `context_asset_string` (`load_association(:context)`).
async fn resolve_conversation_context(
    pool: &PgPool,
    conv: &ConversationRow,
) -> Result<(Option<String>, Option<String>), Fallback> {
    let (Some(ct), Some(cid)) = (conv.context_type.as_deref(), conv.context_id) else {
        return Ok((None, None));
    };
    let (exists, name, prefix) = match ct {
        "Course" => {
            let row = inbox_store::find_course(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            match row {
                Some(c) => (true, c.name, "course"),
                None => (false, None, "course"),
            }
        }
        "Group" => {
            let row = inbox_store::find_group(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            match row {
                Some(g) => (true, g.name, "group"),
                None => (false, None, "group"),
            }
        }
        "Account" => {
            let row = inbox_store::find_account(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            match row {
                Some(a) => (true, a.name, "account"),
                None => (false, None, "account"),
            }
        }
        _ => return Err(Fallback("graphql: unsupported conversation context_type")),
    };
    if !exists {
        return Ok((None, None));
    }
    Ok((name, Some(format!("{prefix}_{cid}"))))
}

struct GqlPerm<'a> {
    facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: NaiveDateTime,
}

impl<'a> GqlPerm<'a> {
    async fn load(
        call: &'a Call,
        mut group_scope: GroupScope,
        or_scope: &OutcomesRubricsScope,
    ) -> Result<GqlPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await
            .map_err(|_| Fallback("graphql: site_admin lookup"))?
            .ok_or(Fallback("graphql: no site admin"))?
            .id;
        if let Some(u) = call.ctx.login.as_ref().map(|l| UserId(l.user.id)) {
            if !group_scope.users.contains(&u) {
                group_scope.users.push(u);
            }
        }
        for aid in [AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)] {
            if !group_scope.accounts.contains(&aid) {
                group_scope.accounts.push(aid);
            }
        }
        let mut facts = load_groups(pool, &group_scope)
            .await
            .map_err(|_| Fallback("graphql: policy load error"))?;
        load_or_facts(pool, &mut facts, or_scope)
            .await
            .map_err(|_| Fallback("graphql: policy or_facts load error"))?;
        Ok(GqlPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    async fn ask<T>(&mut self, mut f: impl FnMut(&Policy<'_>) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        self.flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await
            .map_err(|_| Fallback("graphql: policy settle error"))
    }

    async fn account_grants(&mut self, account_id: i64, user: UserId, right: &str) -> Result<bool, Fallback> {
        self.ask(|p| p.grants(p.account(AccountId(account_id)), Some(user), right))
            .await
    }

    async fn course_grants(&mut self, course_id: i64, user: UserId, right: &str) -> Result<bool, Fallback> {
        self.ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course_id))
                .is_some_and(|c| p.grants(c, Some(user), right))
        })
        .await
    }

    async fn site_admin_grants(&mut self, user: UserId, right: &str) -> Result<bool, Fallback> {
        let sa = self.facts.site_admin;
        self.ask(|p| p.grants(p.account(sa), Some(user), right))
            .await
    }

    async fn account_feature_enabled(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, account_id)
            .await
            .map_err(|_| Fallback("graphql: flag target error"))?;
        self.env
            .feature_enabled(&target, flag)
            .await
            .map_err(|_| Fallback("graphql: flag eval error"))
    }

    async fn site_admin_feature_enabled(&self, flag: &str) -> Result<bool, Fallback> {
        self.account_feature_enabled(self.facts.site_admin.0, flag)
            .await
    }
}

// ============================================================================
// 1. GetConversationsQuery (159 reqs)
// ============================================================================

async fn get_conversations(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_user_id) = var_id(&req.variables, "userID") else {
        return Err(Fallback("graphql: GetConversationsQuery missing userID"));
    };
    let Some(target_user_id) = parse_legacy_id(&raw_user_id) else {
        return Err(Fallback("graphql: GetConversationsQuery non-numeric userID"));
    };
    if target_user_id != req.user_id {
        return Err(Fallback("graphql: GetConversationsQuery other user"));
    }

    ensure_utc_request(req).await?;

    let pool = req.call.ctx.app.db.default_pool();
    let scope_str = var_str(&req.variables, "scope").unwrap_or("");
    let scope = match scope_str {
        "unread" => ConversationScope::Unread,
        "starred" => ConversationScope::Starred,
        "sent" => ConversationScope::Sent,
        "archived" => ConversationScope::Archived,
        _ => ConversationScope::Inbox,
    };

    let filters: Vec<String> = match req.variables.get("filter") {
        Some(Value::Array(arr)) => {
            let mut out = Vec::new();
            for v in arr {
                if let Some(s) = v.as_str() {
                    if !s.trim().is_empty() {
                        out.push(s.to_string());
                    }
                }
            }
            out
        }
        Some(Value::Null) | None => vec![],
        _ => return Err(Fallback("graphql: GetConversationsQuery invalid filter")),
    };

    let after = var_str(&req.variables, "afterConversation");
    let show_horizon = var_bool(&req.variables, "showHorizonConversations").unwrap_or(false);

    let mut cps = inbox_store::list_conversation_participants(
        pool,
        req.user_id,
        scope,
        &filters,
        FilterMode::And,
        false,
        None,
    )
    .await
    .map_err(|_| Fallback("graphql: db error"))?;

    if !show_horizon && !cps.is_empty() {
        let horizon_courses = gio::horizon_student_course_ids(pool, req.user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if !horizon_courses.is_empty() {
            let horizon_tags: HashSet<String> = horizon_courses
                .into_iter()
                .map(|cid| format!("course_{cid}"))
                .collect();
            cps.retain(|cp| {
                !cp.tags
                    .as_deref()
                    .is_some_and(|t| horizon_tags.contains(t))
            });
        }
    }

    let page = paginate_connection(&cps, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_conv_ids: Vec<i64> = page
        .edges
        .iter()
        .map(|(_, cp)| cp.conversation_id)
        .collect();

    let convs = inbox_store::find_conversations(pool, &page_conv_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let conv_map: HashMap<i64, ConversationRow> = convs.into_iter().map(|c| (c.id, c)).collect();

    let msg_counts = gio::conversation_messages_counts_for_user(pool, req.user_id, &page_conv_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let all_parts = gio::conversation_participants_by_conversation_ids(pool, &page_conv_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut parts_by_conv: HashMap<i64, Vec<gio::ConversationParticipantBriefRow>> = HashMap::new();
    for p in all_parts {
        parts_by_conv.entry(p.conversation_id).or_default().push(p);
    }

    let latest_msgs = gio::latest_visible_message_per_conversation(pool, req.user_id, &page_conv_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let latest_msg_map: HashMap<i64, gio::VisibleConversationMessageRow> = latest_msgs
        .into_iter()
        .map(|m| (m.conversation_id, m))
        .collect();

    let mut needed_user_ids: Vec<i64> = Vec::new();
    for parts in parts_by_conv.values() {
        for p in parts.iter().take(10) {
            needed_user_ids.push(p.user_id);
        }
    }
    for m in latest_msg_map.values() {
        if let Some(aid) = m.author_id {
            needed_user_ids.push(aid);
        }
    }
    needed_user_ids.sort_unstable();
    needed_user_ids.dedup();
    let users = inbox_store::users_by_ids(pool, &needed_user_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let user_map: HashMap<i64, UserBrief> = users.into_iter().map(|u| (u.id, u)).collect();

    let mut nodes: Vec<Value> = Vec::with_capacity(page.edges.len());
    for (_, cp) in &page.edges {
        let conv_val = if let Some(conv) = conv_map.get(&cp.conversation_id) {
            let conv_parts = parts_by_conv
                .get(&conv.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let all_p_ids: Vec<i64> = conv_parts.iter().map(|p| p.user_id).collect();
            let audience_ids: Vec<i64> = all_p_ids
                .iter()
                .copied()
                .filter(|&uid| uid != req.user_id)
                .collect();
            let locked =
                replies_locked_for(&req.call, pool, conv, req.user_id, &audience_ids, &all_p_ids)
                    .await?;

            let mut part_nodes = Vec::with_capacity(conv_parts.len().min(10));
            for p in conv_parts.iter().take(10) {
                let mut pm = Map::new();
                let user_v = match user_map.get(&p.user_id) {
                    Some(u) => {
                        let mut um = Map::new();
                        um.insert("shortName".into(), user_short_name_val(u));
                        add_typename(&mut um, apollo, "User");
                        Value::Object(um)
                    }
                    None => Value::Null,
                };
                pm.insert("user".into(), user_v);
                add_typename(&mut pm, apollo, "ConversationParticipant");
                part_nodes.push(Value::Object(pm));
            }
            let mut parts_conn = Map::new();
            parts_conn.insert("nodes".into(), Value::Array(part_nodes));
            add_typename(&mut parts_conn, apollo, "ConversationParticipantConnection");

            let mut msg_nodes = Vec::new();
            if let Some(m) = latest_msg_map.get(&conv.id) {
                let mut mm = Map::new();
                mm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("ConversationMessage", m.id)),
                );
                mm.insert(
                    "body".into(),
                    Value::String(m.body.clone().unwrap_or_default()),
                );
                mm.insert("createdAt".into(), opt_iso8601_utc(m.created_at));
                let author_v = match m.author_id.and_then(|aid| user_map.get(&aid)) {
                    Some(u) => {
                        let mut am = Map::new();
                        am.insert("id".into(), Value::String(encode_relay_id("User", u.id)));
                        am.insert("_id".into(), Value::String(u.id.to_string()));
                        am.insert("name".into(), opt_str(u.name.clone()));
                        am.insert("shortName".into(), user_short_name_val(u));
                        add_typename(&mut am, apollo, "User");
                        Value::Object(am)
                    }
                    None => Value::Null,
                };
                mm.insert("author".into(), author_v);
                add_typename(&mut mm, apollo, "ConversationMessage");
                msg_nodes.push(Value::Object(mm));
            }
            let mut msgs_conn = Map::new();
            msgs_conn.insert("nodes".into(), Value::Array(msg_nodes));
            add_typename(&mut msgs_conn, apollo, "ConversationMessageConnection");

            let mut cm = Map::new();
            cm.insert("_id".into(), Value::String(conv.id.to_string()));
            cm.insert(
                "id".into(),
                Value::String(encode_relay_id("Conversation", conv.id)),
            );
            cm.insert("subject".into(), opt_str(conv.subject.clone()));
            cm.insert(
                "isPrivate".into(),
                Value::Bool(conv.private_hash.as_deref().is_some_and(|s| !s.is_empty())),
            );
            cm.insert("canReply".into(), Value::Bool(!locked));
            cm.insert(
                "conversationMessagesCount".into(),
                json!(msg_counts.get(&conv.id).copied().unwrap_or(0)),
            );
            cm.insert(
                "conversationParticipantsConnection".into(),
                Value::Object(parts_conn),
            );
            cm.insert(
                "conversationMessagesConnection".into(),
                Value::Object(msgs_conn),
            );
            add_typename(&mut cm, apollo, "Conversation");
            Value::Object(cm)
        } else {
            Value::Null
        };

        let mut cpm = Map::new();
        cpm.insert("_id".into(), Value::String(cp.id.to_string()));
        cpm.insert(
            "id".into(),
            Value::String(encode_relay_id("ConversationParticipant", cp.id)),
        );
        cpm.insert("label".into(), opt_str(cp.label.clone()));
        cpm.insert(
            "workflowState".into(),
            Value::String(cp.workflow_state.clone()),
        );
        cpm.insert("conversation".into(), conv_val);
        add_typename(&mut cpm, apollo, "ConversationParticipant");
        nodes.push(Value::Object(cpm));
    }

    let mut page_info = Map::new();
    page_info.insert("endCursor".into(), opt_str(page.end_cursor));
    page_info.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    add_typename(&mut page_info, apollo, "PageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    add_typename(&mut conn, apollo, "ConversationParticipantConnection");

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(req.user_id.to_string()));
    user_obj.insert(
        "id".into(),
        Value::String(encode_relay_id("User", req.user_id)),
    );
    user_obj.insert("conversationsConnection".into(), Value::Object(conn));
    add_typename(&mut user_obj, apollo, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 2. GetConversationMessagesQuery (30 reqs) & ReplyConversationQuery (19 reqs)
// ============================================================================

pub(super) async fn build_message_nodes(
    req: &GqlRequest,
    pool: &PgPool,
    messages: &[&gio::VisibleConversationMessageRow],
    root: &AccountBrief,
    can_add_pronouns: bool,
    apollo: bool,
) -> Result<Vec<Value>, Fallback> {
    let msg_ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
    if messages.iter().any(|m| {
        m.media_comment_id.as_deref().is_some_and(|s| !s.is_empty())
            || m.has_media_objects == Some(true)
            || m.has_attachments == Some(true)
    }) {
        return Err(Fallback("graphql: conversation message with attachments or media"));
    }
    let with_att = gio::messages_with_attachment_associations(pool, &msg_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !with_att.is_empty() {
        return Err(Fallback("graphql: conversation message attachment_associations"));
    }

    let cmp_rows = gio::message_participant_user_ids(pool, &msg_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut cmp_by_msg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut user_ids: Vec<i64> = Vec::new();
    for (mid, uid) in cmp_rows {
        cmp_by_msg.entry(mid).or_default().push(uid);
        user_ids.push(uid);
    }
    for m in messages {
        if let Some(aid) = m.author_id {
            user_ids.push(aid);
        }
    }
    user_ids.sort_unstable();
    user_ids.dedup();
    let users = inbox_store::users_by_ids(pool, &user_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let user_map: HashMap<i64, UserBrief> = users.into_iter().map(|u| (u.id, u)).collect();

    let origin = &req.call.origin;
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        let mut mm = Map::new();
        mm.insert("_id".into(), Value::String(m.id.to_string()));
        mm.insert(
            "id".into(),
            Value::String(encode_relay_id("ConversationMessage", m.id)),
        );
        mm.insert("createdAt".into(), opt_iso8601_utc(m.created_at));
        mm.insert(
            "body".into(),
            Value::String(m.body.clone().unwrap_or_default()),
        );
        mm.insert("attachments".into(), Value::Array(vec![]));
        let author_v = match m.author_id.and_then(|aid| user_map.get(&aid)) {
            Some(u) => inbox_user_json(u, origin, root, can_add_pronouns, apollo)?,
            None => Value::Null,
        };
        mm.insert("author".into(), author_v);
        mm.insert("mediaComment".into(), Value::Null);

        let cmps = cmp_by_msg.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut recip_vals = Vec::new();
        if cmps.len() == 1 {
            if let Some(u) = user_map.get(&cmps[0]) {
                recip_vals.push(inbox_user_json(u, origin, root, can_add_pronouns, apollo)?);
            }
        } else {
            for &uid in cmps {
                if uid == req.user_id {
                    continue;
                }
                if let Some(u) = user_map.get(&uid) {
                    recip_vals.push(inbox_user_json(u, origin, root, can_add_pronouns, apollo)?);
                }
            }
        }
        mm.insert("recipients".into(), Value::Array(recip_vals));
        add_typename(&mut mm, apollo, "ConversationMessage");
        out.push(Value::Object(mm));
    }
    Ok(out)
}

async fn get_conversation_messages(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_conv_id) = var_id(&req.variables, "conversationID") else {
        return Err(Fallback(
            "graphql: GetConversationMessagesQuery missing conversationID",
        ));
    };
    let Some(conv_id) = parse_legacy_id(&raw_conv_id) else {
        return Err(Fallback(
            "graphql: GetConversationMessagesQuery non-numeric conversationID",
        ));
    };
    ensure_utc_request(req).await?;

    let pool = req.call.ctx.app.db.default_pool();
    let Some(conv) = inbox_store::find_conversation(pool, conv_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };
    // Authorization matching `GraphQLNodeLoader` "Conversation":
    // `next nil unless conversation&.conversation_participants&.where(user: ctx[:current_user])&.first`
    let Some(_) = inbox_store::find_participant(pool, req.user_id, conv_id, false)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };

    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .ok_or(Fallback("graphql: root account missing"))?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");

    let all_parts = gio::conversation_participants_by_conversation_ids(pool, &[conv_id])
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let all_p_ids: Vec<i64> = all_parts.iter().map(|p| p.user_id).collect();
    let audience_ids: Vec<i64> = all_p_ids
        .iter()
        .copied()
        .filter(|&uid| uid != req.user_id)
        .collect();
    let locked =
        replies_locked_for(&req.call, pool, &conv, req.user_id, &audience_ids, &all_p_ids).await?;
    let (context_name, context_asset_string) = resolve_conversation_context(pool, &conv).await?;

    // Paginate participants with default page size (20)
    let p_page = paginate_connection(&all_parts, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut p_user_ids: Vec<i64> = p_page.edges.iter().map(|(_, p)| p.user_id).collect();
    p_user_ids.sort_unstable();
    p_user_ids.dedup();
    let p_users = inbox_store::users_by_ids(pool, &p_user_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let p_user_map: HashMap<i64, UserBrief> = p_users.into_iter().map(|u| (u.id, u)).collect();

    let mut part_nodes = Vec::with_capacity(p_page.edges.len());
    for (_, p) in &p_page.edges {
        part_nodes.push(inbox_participant_json(
            p.id,
            p.label.as_deref(),
            &p.workflow_state,
            p_user_map.get(&p.user_id),
            &req.call.origin,
            &root,
            can_add_pronouns,
            apollo,
        )?);
    }
    let mut parts_conn = Map::new();
    parts_conn.insert("nodes".into(), Value::Array(part_nodes));
    add_typename(&mut parts_conn, apollo, "ConversationParticipantConnection");

    let all_msgs = gio::visible_messages_for_conversation(pool, req.user_id, conv_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let after = var_str(&req.variables, "afterMessage");
    let m_page = paginate_connection(&all_msgs, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_msgs: Vec<&gio::VisibleConversationMessageRow> =
        m_page.edges.iter().map(|(_, m)| *m).collect();
    let msg_nodes =
        build_message_nodes(req, pool, &page_msgs, &root, can_add_pronouns, apollo).await?;

    let mut m_page_info = Map::new();
    m_page_info.insert("endCursor".into(), opt_str(m_page.end_cursor));
    m_page_info.insert("hasNextPage".into(), Value::Bool(m_page.has_next_page));
    add_typename(&mut m_page_info, apollo, "PageInfo");

    let mut msgs_conn = Map::new();
    msgs_conn.insert("nodes".into(), Value::Array(msg_nodes));
    msgs_conn.insert("pageInfo".into(), Value::Object(m_page_info));
    add_typename(&mut msgs_conn, apollo, "ConversationMessageConnection");

    let mut cm = Map::new();
    cm.insert("_id".into(), Value::String(conv.id.to_string()));
    cm.insert(
        "id".into(),
        Value::String(encode_relay_id("Conversation", conv.id)),
    );
    cm.insert(
        "contextId".into(),
        opt_str(conv.context_id.map(|id| id.to_string())),
    );
    cm.insert("contextType".into(), opt_str(conv.context_type.clone()));
    cm.insert("contextName".into(), opt_str(context_name));
    cm.insert("contextAssetString".into(), opt_str(context_asset_string));
    cm.insert("subject".into(), opt_str(conv.subject.clone()));
    cm.insert("canReply".into(), Value::Bool(!locked));
    cm.insert(
        "isPrivate".into(),
        Value::Bool(conv.private_hash.as_deref().is_some_and(|s| !s.is_empty())),
    );
    cm.insert(
        "conversationParticipantsConnection".into(),
        Value::Object(parts_conn),
    );
    cm.insert(
        "conversationMessagesConnection".into(),
        Value::Object(msgs_conn),
    );
    add_typename(&mut cm, apollo, "Conversation");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(cm));
    Ok(req.call.json(data_response(data)))
}

async fn reply_conversation(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_conv_id) = var_id(&req.variables, "conversationID") else {
        return Err(Fallback("graphql: ReplyConversationQuery missing conversationID"));
    };
    let Some(conv_id) = parse_legacy_id(&raw_conv_id) else {
        return Err(Fallback(
            "graphql: ReplyConversationQuery non-numeric conversationID",
        ));
    };
    ensure_utc_request(req).await?;

    let pool = req.call.ctx.app.db.default_pool();
    let Some(conv) = inbox_store::find_conversation(pool, conv_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };
    let Some(_) = inbox_store::find_participant(pool, req.user_id, conv_id, false)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };

    let filter_participants: Option<Vec<i64>> = match req.variables.get("participants") {
        Some(Value::Array(arr)) => {
            let mut ids = Vec::with_capacity(arr.len());
            for v in arr {
                let raw = match v {
                    Value::String(s) => s.as_str(),
                    _ => return Err(Fallback("graphql: ReplyConversationQuery non-string participant")),
                };
                let uid = parse_relay_or_legacy_id(raw, "User")
                    .map_err(|_| Fallback("graphql: ReplyConversationQuery invalid participant id"))?;
                ids.push(uid);
            }
            Some(ids)
        }
        Some(Value::Null) | None => None,
        _ => return Err(Fallback("graphql: ReplyConversationQuery invalid participants")),
    };

    let created_before: Option<NaiveDateTime> = match req.variables.get("createdBefore") {
        Some(Value::String(s)) => {
            let dt = chrono::DateTime::parse_from_rfc3339(s)
                .map_err(|_| Fallback("graphql: ReplyConversationQuery createdBefore parse"))?;
            Some(dt.naive_utc())
        }
        Some(Value::Null) | None => None,
        _ => return Err(Fallback("graphql: ReplyConversationQuery invalid createdBefore")),
    };

    let first = var_i64(&req.variables, "first");

    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .ok_or(Fallback("graphql: root account missing"))?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");

    let (context_name, context_asset_string) = resolve_conversation_context(pool, &conv).await?;
    let mut all_msgs = gio::visible_messages_for_conversation(pool, req.user_id, conv_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    if let Some(ref req_pids) = filter_participants {
        if !all_msgs.is_empty() && !req_pids.is_empty() {
            let mids: Vec<i64> = all_msgs.iter().map(|m| m.id).collect();
            let cmp_rows = gio::message_participant_user_ids(pool, &mids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            let mut by_msg: HashMap<i64, HashSet<i64>> = HashMap::new();
            for (mid, uid) in cmp_rows {
                by_msg.entry(mid).or_default().insert(uid);
            }
            all_msgs.retain(|m| {
                by_msg
                    .get(&m.id)
                    .is_some_and(|set| req_pids.iter().all(|p| set.contains(p)))
            });
        }
    }

    if let Some(cb) = created_before {
        // Truncate sub-second nanoseconds to match Ruby's `Time.zone.parse(message.created_at.to_s) <= created_before`
        all_msgs.retain(|m| {
            m.created_at.is_some_and(|dt| {
                let truncated = dt
                    .date()
                    .and_hms_opt(
                        chrono::Timelike::hour(&dt),
                        chrono::Timelike::minute(&dt),
                        chrono::Timelike::second(&dt),
                    )
                    .unwrap_or(dt);
                truncated <= cb
            })
        });
    }

    let m_page = paginate_connection(&all_msgs, first, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_msgs: Vec<&gio::VisibleConversationMessageRow> =
        m_page.edges.iter().map(|(_, m)| *m).collect();
    let msg_nodes =
        build_message_nodes(req, pool, &page_msgs, &root, can_add_pronouns, apollo).await?;

    let mut msgs_conn = Map::new();
    msgs_conn.insert("nodes".into(), Value::Array(msg_nodes));
    add_typename(&mut msgs_conn, apollo, "ConversationMessageConnection");

    let mut cm = Map::new();
    cm.insert(
        "id".into(),
        Value::String(encode_relay_id("Conversation", conv.id)),
    );
    cm.insert("_id".into(), Value::String(conv.id.to_string()));
    cm.insert("contextName".into(), opt_str(context_name));
    cm.insert("contextAssetString".into(), opt_str(context_asset_string));
    cm.insert("contextType".into(), opt_str(conv.context_type.clone()));
    cm.insert("subject".into(), opt_str(conv.subject.clone()));
    cm.insert(
        "conversationMessagesConnection".into(),
        Value::Object(msgs_conn),
    );
    add_typename(&mut cm, apollo, "Conversation");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(cm));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 3. UpdateConversationParticipants (38 reqs)
// ============================================================================

async fn update_conversation_participants(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(Value::Array(raw_ids)) = req.variables.get("conversationIds") else {
        return Err(Fallback(
            "graphql: UpdateConversationParticipants missing conversationIds",
        ));
    };
    let mut conv_ids: Vec<i64> = Vec::with_capacity(raw_ids.len());
    for v in raw_ids {
        let raw = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => {
                return Err(Fallback(
                    "graphql: UpdateConversationParticipants non-string id",
                ));
            }
        };
        let id = parse_relay_or_legacy_id(&raw, "Conversation").map_err(|_| {
            Fallback("graphql: UpdateConversationParticipants invalid conversation id")
        })?;
        conv_ids.push(id);
    }

    let starred = match req.variables.get("starred") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Null) | None => None,
        _ => return Err(Fallback("graphql: UpdateConversationParticipants invalid starred")),
    };
    let subscribed = match req.variables.get("subscribed") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Null) | None => None,
        _ => {
            return Err(Fallback(
                "graphql: UpdateConversationParticipants invalid subscribed",
            ));
        }
    };
    let workflow_state = match req.variables.get("workflowState") {
        Some(Value::String(s)) => {
            if !matches!(s.as_str(), "read" | "unread" | "archived") {
                return Err(Fallback(
                    "graphql: UpdateConversationParticipants invalid workflowState",
                ));
            }
            Some(s.as_str())
        }
        Some(Value::Null) | None => None,
        _ => {
            return Err(Fallback(
                "graphql: UpdateConversationParticipants non-string workflowState",
            ));
        }
    };

    let pool = req.call.ctx.app.db.default_pool();
    let found_convs = inbox_store::find_conversations(pool, &conv_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let conv_is_private: HashMap<i64, bool> = found_convs
        .iter()
        .map(|c| {
            (
                c.id,
                c.private_hash.as_deref().is_some_and(|h| !h.is_empty()),
            )
        })
        .collect();
    let found_conv_ids: HashSet<i64> = found_convs.iter().map(|c| c.id).collect();

    let mut errors: Vec<Value> = Vec::new();
    let mut seen_missing: HashSet<i64> = HashSet::new();
    let mut existing_ids: Vec<i64> = Vec::new();
    for &cid in &conv_ids {
        if !found_conv_ids.contains(&cid) {
            if seen_missing.insert(cid) {
                let mut em = Map::new();
                em.insert(
                    "message".into(),
                    Value::String("Unable to find Conversation".into()),
                );
                add_typename(&mut em, apollo, "ValidationError");
                errors.push(Value::Object(em));
            }
        } else if !existing_ids.contains(&cid) {
            existing_ids.push(cid);
        }
    }

    let mut cps = Vec::new();
    for &cid in &existing_ids {
        if let Some(cp) = inbox_store::find_participant(pool, req.user_id, cid, false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            cps.push(cp);
        }
    }
    let cp_conv_ids: HashSet<i64> = cps.iter().map(|cp| cp.conversation_id).collect();
    for &cid in &existing_ids {
        if !cp_conv_ids.contains(&cid) {
            let mut em = Map::new();
            em.insert(
                "message".into(),
                Value::String("Insufficient permissions".into()),
            );
            add_typename(&mut em, apollo, "ValidationError");
            errors.push(Value::Object(em));
        }
    }

    let now = req.call.ctx.clock.now_naive();
    let mut updated_cps: Vec<ConversationParticipantRow> = Vec::with_capacity(cps.len());
    for mut cp in cps {
        let old_ws = cp.workflow_state.clone();
        if let Some(ws) = workflow_state {
            cp.workflow_state = ws.to_string();
        }
        if let Some(st) = starred {
            cp.label = if st { Some("starred".into()) } else { None };
        }
        if let Some(sub_val) = subscribed {
            let is_private = conv_is_private.get(&cp.conversation_id).copied().unwrap_or(false);
            if !is_private {
                let was_sub = cp.subscribed.unwrap_or(false);
                if sub_val != was_sub {
                    if sub_val {
                        // Subscribing from unsubscribed triggers `update_cached_data` in Rails.
                        return Err(Fallback(
                            "graphql: UpdateConversationParticipants resubscribe",
                        ));
                    } else {
                        cp.subscribed = Some(false);
                        if cp.workflow_state == "unread" {
                            cp.workflow_state = "read".into();
                        }
                    }
                }
            }
        }
        let saved = inbox_store::save_participant(pool, &cp, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        if old_ws != saved.workflow_state
            && (old_ws == "unread" || saved.workflow_state == "unread")
        {
            let delta = if saved.workflow_state == "unread" {
                1
            } else {
                -1
            };
            inbox_store::bump_unread_count(pool, req.user_id, delta, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
        updated_cps.push(saved);
    }

    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(crate::api::Fallback::after_write)?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");

    let user_brief = if !updated_cps.is_empty() {
        inbox_store::users_by_ids(pool, &[req.user_id])
            .await
            .map_err(crate::api::Fallback::after_write)?
            .into_iter()
            .next()
    } else {
        None
    };

    let mut payload = Map::new();
    if updated_cps.is_empty() {
        payload.insert("conversationParticipants".into(), Value::Null);
    } else {
        let mut nodes = Vec::with_capacity(updated_cps.len());
        for cp in &updated_cps {
            nodes.push(inbox_participant_json(
                cp.id,
                cp.label.as_deref(),
                &cp.workflow_state,
                user_brief.as_ref(),
                &req.call.origin,
                &root,
                can_add_pronouns,
                apollo,
            )?);
        }
        payload.insert("conversationParticipants".into(), Value::Array(nodes));
    }
    if errors.is_empty() {
        payload.insert("errors".into(), Value::Null);
    } else {
        payload.insert("errors".into(), Value::Array(errors));
    }
    add_typename(&mut payload, apollo, "UpdateConversationParticipantsPayload");

    let mut data = Map::new();
    data.insert(
        "updateConversationParticipants".into(),
        Value::Object(payload),
    );
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 4. GetUserInboxLabels (8 reqs)
// ============================================================================

async fn get_user_inbox_labels(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_user_id) = var_id(&req.variables, "userID") else {
        return Err(Fallback("graphql: GetUserInboxLabels missing userID"));
    };
    let Some(target_user_id) = parse_legacy_id(&raw_user_id) else {
        return Err(Fallback("graphql: GetUserInboxLabels non-numeric userID"));
    };
    if target_user_id != req.user_id {
        return Err(Fallback("graphql: GetUserInboxLabels other user"));
    }

    let pool = req.call.ctx.app.db.default_pool();
    let prefs_raw = or_db::user_preferences(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut labels: Vec<Value> = Vec::new();
    if let Some(raw) = prefs_raw.as_deref().filter(|s| !s.trim().is_empty()) {
        let doc = yaml::decode(raw).map_err(|_| Fallback("graphql: user preferences YAML decode"))?;
        if let Some(val) = doc.get("inbox_labels") {
            match val {
                Yaml::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            labels.push(Value::String(s.to_string()));
                        } else {
                            return Err(Fallback("graphql: non-string inbox_label"));
                        }
                    }
                }
                Yaml::Nil => {}
                _ => return Err(Fallback("graphql: non-array inbox_labels")),
            }
        }
    }

    let mut user_obj = Map::new();
    user_obj.insert(
        "id".into(),
        Value::String(encode_relay_id("User", req.user_id)),
    );
    user_obj.insert("inboxLabels".into(), Value::Array(labels));
    add_typename(&mut user_obj, apollo, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. LearningOutcomesGroupQuery (135 reqs, 2 variants)
// ============================================================================

async fn find_or_create_root_outcome_group(
    req: &GqlRequest,
    context: Option<(&str, i64)>,
    title: &str,
    root_account_id: i64,
) -> Result<LearningOutcomeGroupRow, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if let Some(g) = or_db::find_root_outcome_group(pool, context)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Ok(g);
    }
    // write-safety: find-or-create root outcome group; Rails' rerun finds it
    or_writes::create_outcome_group(
        pool,
        context,
        None,
        None,
        title,
        None,
        None,
        root_account_id,
        req.call.ctx.clock.now_naive(),
    )
    .await
    .map_err(crate::api::Fallback::after_write)
}

fn outcome_group_brief_json(id: i64, title: &str, apollo: bool) -> Value {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(id.to_string()));
    m.insert("title".into(), Value::String(title.to_string()));
    add_typename(&mut m, apollo, "LearningOutcomeGroup");
    Value::Object(m)
}

async fn child_groups_conn_json(
    pool: &PgPool,
    group_id: i64,
    cursor: Option<&str>,
    apollo: bool,
) -> Result<Value, Fallback> {
    let children = gio::active_child_outcome_groups(pool, group_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let page = paginate_connection(&children, None, cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    let nodes: Vec<Value> = page
        .edges
        .iter()
        .map(|(_, g)| outcome_group_brief_json(g.id, &g.title, apollo))
        .collect();
    let mut pi = Map::new();
    pi.insert("endCursor".into(), opt_str(page.end_cursor));
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    add_typename(&mut pi, apollo, "PageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    add_typename(&mut conn, apollo, "LearningOutcomeGroupConnection");
    Ok(Value::Object(conn))
}

pub(super) async fn authorize_outcome_group_read(
    req: &GqlRequest,
    group: &LearningOutcomeGroupRow,
) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    match (group.context_type.as_deref(), group.context_id) {
        (Some("Account"), Some(aid)) => {
            let scope = GroupScope {
                users: vec![me],
                accounts: vec![AccountId(aid)],
                ..Default::default()
            };
            let mut perm = GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
            perm.account_grants(aid, me, "read_outcomes").await
        }
        (Some("Course"), Some(cid)) => {
            let Some(course) = or_db::find_course(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return Ok(false);
            };
            let scope = GroupScope {
                users: vec![me],
                courses: vec![CourseId(cid)],
                accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
                ..Default::default()
            };
            let mut perm = GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
            perm.course_grants(cid, me, "read_outcomes").await
        }
        (None, None) | (_, None) => {
            let scope = GroupScope {
                users: vec![me],
                ..Default::default()
            };
            let mut perm = GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
            perm.site_admin_grants(me, "read_global_outcomes").await
        }
        _ => Err(Fallback("graphql: unknown outcome group context_type")),
    }
}

/// Variant A: `ui/shared/outcomes/graphql/Management.js` `CHILD_GROUPS_QUERY`.
async fn learning_outcomes_child_groups(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return Err(Fallback("graphql: LearningOutcomesGroupQuery missing id"));
    };
    let Some(node_type) = var_str(&req.variables, "type") else {
        return Err(Fallback("graphql: LearningOutcomesGroupQuery missing type"));
    };
    let Some(id) = parse_legacy_id(&raw_id) else {
        return Err(Fallback(
            "graphql: LearningOutcomesGroupQuery non-numeric id",
        ));
    };
    let cursor = var_str(&req.variables, "childGroupsCursor");
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);

    let ctx_val = match node_type {
        "Account" => {
            let Some(acct) = or_db::find_account(pool, id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return null_field(req, "context");
            };
            let scope = GroupScope {
                users: vec![me],
                accounts: vec![AccountId(acct.id)],
                ..Default::default()
            };
            let mut perm = GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
            if !perm.account_grants(acct.id, me, "read").await? {
                return null_field(req, "context");
            }
            let root_acct_id = acct.root_account_id.filter(|&r| r != 0).unwrap_or(acct.id);
            let root_group = find_or_create_root_outcome_group(
                req,
                Some(("Account", acct.id)),
                acct.name.as_deref().unwrap_or("ROOT"),
                root_acct_id,
            )
            .await?;
            let child_conn = child_groups_conn_json(pool, root_group.id, cursor, apollo).await?;
            let mut rg = Map::new();
            rg.insert("_id".into(), Value::String(root_group.id.to_string()));
            rg.insert("title".into(), Value::String(root_group.title));
            rg.insert("childGroups".into(), child_conn);
            add_typename(&mut rg, apollo, "LearningOutcomeGroup");

            let mut m = Map::new();
            m.insert("_id".into(), Value::String(acct.id.to_string()));
            m.insert("rootOutcomeGroup".into(), Value::Object(rg));
            add_typename(&mut m, apollo, "Account");
            Value::Object(m)
        }
        "Course" => {
            let Some(course) = or_db::find_course(pool, id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return null_field(req, "context");
            };
            let scope = GroupScope {
                users: vec![me],
                courses: vec![CourseId(course.id)],
                accounts: vec![
                    AccountId(course.account_id),
                    AccountId(course.root_account_id),
                ],
                ..Default::default()
            };
            let mut perm = GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
            if !perm.course_grants(course.id, me, "read").await? {
                return null_field(req, "context");
            }
            let root_group = find_or_create_root_outcome_group(
                req,
                Some(("Course", course.id)),
                course.name.as_deref().unwrap_or("ROOT"),
                course.root_account_id,
            )
            .await?;
            let child_conn = child_groups_conn_json(pool, root_group.id, cursor, apollo).await?;
            let mut rg = Map::new();
            rg.insert("_id".into(), Value::String(root_group.id.to_string()));
            rg.insert("title".into(), Value::String(root_group.title));
            rg.insert("childGroups".into(), child_conn);
            add_typename(&mut rg, apollo, "LearningOutcomeGroup");

            let mut m = Map::new();
            m.insert("_id".into(), Value::String(course.id.to_string()));
            m.insert("rootOutcomeGroup".into(), Value::Object(rg));
            add_typename(&mut m, apollo, "Course");
            Value::Object(m)
        }
        "LearningOutcomeGroup" => {
            let Some(group) = gio::find_outcome_group_by_id(pool, id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return null_field(req, "context");
            };
            if !authorize_outcome_group_read(req, &group).await? {
                return null_field(req, "context");
            }
            let parent_val = match group.learning_outcome_group_id {
                Some(pid) => match gio::find_outcome_group_by_id(pool, pid)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
                {
                    Some(pg) => outcome_group_brief_json(pg.id, &pg.title, apollo),
                    None => Value::Null,
                },
                None => Value::Null,
            };
            let child_conn = child_groups_conn_json(pool, group.id, cursor, apollo).await?;
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(group.id.to_string()));
            m.insert("title".into(), Value::String(group.title));
            m.insert("parentOutcomeGroup".into(), parent_val);
            m.insert("childGroups".into(), child_conn);
            add_typename(&mut m, apollo, "LearningOutcomeGroup");
            Value::Object(m)
        }
        _ => {
            return Err(Fallback(
                "graphql: LearningOutcomesGroupQuery unexpected NodeType",
            ));
        }
    };

    let mut data = Map::new();
    data.insert("context".into(), ctx_val);
    Ok(req.call.json(data_response(data)))
}

async fn parent_accounts_conn_json(
    req: &GqlRequest,
    account_id: i64,
    cursor: Option<&str>,
    apollo: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let chain = or_db::account_chain_ids(pool, account_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    // `account.account_chain - [account]`
    let parent_ids: Vec<i64> = chain.into_iter().filter(|&id| id != account_id).collect();
    let page = paginate_connection(&parent_ids, None, cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut nodes = Vec::with_capacity(page.edges.len());
    for &(_, &pid) in &page.edges {
        let Some(pa) = or_db::find_account(pool, pid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        else {
            continue;
        };
        let pa_root_id = pa.root_account_id.filter(|&r| r != 0).unwrap_or(pa.id);
        let rg = find_or_create_root_outcome_group(
            req,
            Some(("Account", pa.id)),
            pa.name.as_deref().unwrap_or("ROOT"),
            pa_root_id,
        )
        .await?;
        let mut am = Map::new();
        am.insert(
            "rootOutcomeGroup".into(),
            outcome_group_brief_json(rg.id, &rg.title, apollo),
        );
        add_typename(&mut am, apollo, "Account");
        nodes.push(Value::Object(am));
    }

    let mut pi = Map::new();
    pi.insert("endCursor".into(), opt_str(page.end_cursor));
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    add_typename(&mut pi, apollo, "PageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    add_typename(&mut conn, apollo, "AccountConnection");
    Ok(Value::Object(conn))
}

/// Variant B: `ui/shared/outcomes/graphql/Outcomes.js` `FIND_GROUPS_QUERY`.
async fn learning_outcomes_find_groups(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return Err(Fallback("graphql: LearningOutcomesGroupQuery(find) missing id"));
    };
    let Some(node_type) = var_str(&req.variables, "type") else {
        return Err(Fallback(
            "graphql: LearningOutcomesGroupQuery(find) missing type",
        ));
    };
    let Some(id) = parse_legacy_id(&raw_id) else {
        return Err(Fallback(
            "graphql: LearningOutcomesGroupQuery(find) non-numeric id",
        ));
    };
    let Some(include_global) = var_bool(&req.variables, "includeGlobalRootGroup") else {
        return Err(Fallback(
            "graphql: LearningOutcomesGroupQuery(find) missing includeGlobalRootGroup",
        ));
    };
    let cursor = var_str(&req.variables, "parentAccountsCursor");
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);

    let ctx_val = match node_type {
        "Account" => {
            if let Some(acct) = or_db::find_account(pool, id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            {
                let scope = GroupScope {
                    users: vec![me],
                    accounts: vec![AccountId(acct.id)],
                    ..Default::default()
                };
                let mut perm =
                    GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
                if perm.account_grants(acct.id, me, "read").await? {
                    let pa_conn = parent_accounts_conn_json(req, acct.id, cursor, apollo).await?;
                    let mut m = Map::new();
                    m.insert("_id".into(), Value::String(acct.id.to_string()));
                    m.insert("parentAccountsConnection".into(), pa_conn);
                    add_typename(&mut m, apollo, "Account");
                    Value::Object(m)
                } else {
                    Value::Null
                }
            } else {
                Value::Null
            }
        }
        "Course" => {
            if let Some(course) = or_db::find_course(pool, id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            {
                let scope = GroupScope {
                    users: vec![me],
                    courses: vec![CourseId(course.id)],
                    accounts: vec![
                        AccountId(course.account_id),
                        AccountId(course.root_account_id),
                    ],
                    ..Default::default()
                };
                let mut perm =
                    GqlPerm::load(&req.call, scope, &OutcomesRubricsScope::default()).await?;
                if perm.course_grants(course.id, me, "read").await? {
                    let acct = or_db::find_account(pool, course.account_id)
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?;
                    let acct_val = match acct {
                        Some(a) => {
                            let root_acct_id =
                                a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id);
                            let rg = find_or_create_root_outcome_group(
                                req,
                                Some(("Account", a.id)),
                                a.name.as_deref().unwrap_or("ROOT"),
                                root_acct_id,
                            )
                            .await?;
                            let pa_conn =
                                parent_accounts_conn_json(req, a.id, cursor, apollo).await?;
                            let mut am = Map::new();
                            am.insert(
                                "rootOutcomeGroup".into(),
                                outcome_group_brief_json(rg.id, &rg.title, apollo),
                            );
                            am.insert("parentAccountsConnection".into(), pa_conn);
                            add_typename(&mut am, apollo, "Account");
                            Value::Object(am)
                        }
                        None => Value::Null,
                    };
                    let mut cm = Map::new();
                    cm.insert("_id".into(), Value::String(course.id.to_string()));
                    cm.insert("account".into(), acct_val);
                    add_typename(&mut cm, apollo, "Course");
                    Value::Object(cm)
                } else {
                    Value::Null
                }
            } else {
                Value::Null
            }
        }
        _ => {
            return Err(Fallback(
                "graphql: LearningOutcomesGroupQuery(find) unexpected NodeType",
            ));
        }
    };

    let mut data = Map::new();
    data.insert("context".into(), ctx_val);

    if include_global {
        let Some(raw_rg_id) = var_id(&req.variables, "rootGroupId") else {
            return Err(Fallback(
                "graphql: LearningOutcomesGroupQuery(find) missing rootGroupId",
            ));
        };
        let rg_id = parse_relay_or_legacy_id(&raw_rg_id, "LearningOutcomeGroup").map_err(|_| {
            Fallback("graphql: LearningOutcomesGroupQuery(find) invalid rootGroupId")
        })?;
        let global_val = match gio::find_outcome_group_by_id(pool, rg_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            Some(g) if authorize_outcome_group_read(req, &g).await? => {
                let mut gm = Map::new();
                gm.insert("_id".into(), Value::String(g.id.to_string()));
                add_typename(&mut gm, apollo, "LearningOutcomeGroup");
                Value::Object(gm)
            }
            _ => Value::Null,
        };
        data.insert("globalRootGroup".into(), global_val);
    }

    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. SearchGroupOutcomesQuery (65 reqs) & GroupDetailWithSearchQuery (4 reqs)
// ============================================================================

fn map_canvas_pg_locale(locale: &str) -> Option<&'static str> {
    match locale {
        "ar" => Some("arabic"),
        "ca" | "es" => Some("spanish"),
        "da" | "da-x-k12" => Some("danish"),
        "de" => Some("german"),
        "en-AU" | "en-CA" | "en-GB" | "en" => Some("english"),
        "fr" | "fr-CA" => Some("french"),
        "it" => Some("italian"),
        "hu" => Some("hungarian"),
        "nl" => Some("dutch"),
        "nb" | "nb-x-k12" => Some("norwegian"),
        "pt" | "pt-BR" => Some("portuguese"),
        "ru" => Some("russian"),
        "fi" => Some("finnish"),
        "sv" | "sv-x-k12" => Some("swedish"),
        "tr" => Some("turkish"),
        _ => None,
    }
}

struct ParsedOutcomeCriterion {
    mastery_points: Option<f64>,
    ratings: Vec<(String, f64)>,
}

fn parse_outcome_criterion(data: Option<&str>) -> Result<ParsedOutcomeCriterion, Fallback> {
    let default = || ParsedOutcomeCriterion {
        mastery_points: Some(3.0),
        ratings: vec![
            ("Exceeds Expectations".into(), 5.0),
            ("Meets Expectations".into(), 3.0),
            ("Does Not Meet Expectations".into(), 0.0),
        ],
    };
    let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
        return Ok(default());
    };
    let doc = yaml::decode(raw).map_err(|_| Fallback("graphql: outcome YAML decode"))?;
    let Some(crit) = doc.get("rubric_criterion") else {
        return Ok(default());
    };
    let mastery_points = crit.get("mastery_points").and_then(Yaml::as_f64);
    let mut ratings = Vec::new();
    if let Some(arr) = crit.get("ratings").and_then(Yaml::as_array) {
        for r in arr {
            let desc = r
                .get("description")
                .and_then(Yaml::as_str)
                .unwrap_or("")
                .to_string();
            let pts = r.get("points").and_then(Yaml::as_f64).unwrap_or(0.0);
            ratings.push((desc, pts));
        }
    }
    Ok(ParsedOutcomeCriterion {
        mastery_points,
        ratings,
    })
}

async fn search_group_outcomes(req: &GqlRequest, apollo: bool, is_detail_query: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return Err(Fallback("graphql: SearchGroupOutcomesQuery missing id"));
    };
    let Some(group_id) = parse_legacy_id(&raw_id) else {
        return Err(Fallback(
            "graphql: SearchGroupOutcomesQuery non-numeric id",
        ));
    };
    let Some(outcomes_ctx_id_raw) = var_id(&req.variables, "outcomesContextId") else {
        return Err(Fallback(
            "graphql: SearchGroupOutcomesQuery missing outcomesContextId",
        ));
    };
    let Some(outcomes_ctx_type) = var_str(&req.variables, "outcomesContextType") else {
        return Err(Fallback(
            "graphql: SearchGroupOutcomesQuery missing outcomesContextType",
        ));
    };
    let outcomes_ctx_id = outcomes_ctx_id_raw.parse::<i64>().unwrap_or(0);
    let search_query = var_str(&req.variables, "searchQuery");
    let cursor = var_str(&req.variables, "outcomesCursor");
    let target_group_id = var_id(&req.variables, "targetGroupId").and_then(|s| parse_legacy_id(&s));
    let include_is_imported = if is_detail_query {
        var_bool(&req.variables, "outcomeIsImported").unwrap_or(false)
    } else {
        false
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(group) = gio::find_outcome_group_by_id(pool, group_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "group");
    };
    if !authorize_outcome_group_read(req, &group).await? {
        return null_field(req, "group");
    }

    let group_ids = gio::recursive_outcome_group_ids(pool, group.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    // Compute tokens if `searchQuery` is provided (non-null)
    let tokens: Option<Vec<String>> = if let Some(q) = search_query {
        let root_account_id = match (group.context_type.as_deref(), group.context_id) {
            (Some("Course"), Some(cid)) => or_db::find_course(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
                .map(|c| c.root_account_id)
                .unwrap_or(req.call.ctx.domain_root_account.id),
            (Some("Account"), Some(aid)) => or_db::find_account(pool, aid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
                .map(|a| a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id))
                .unwrap_or(req.call.ctx.domain_root_account.id),
            _ => req.call.ctx.domain_root_account.id,
        };
        let default_locale = or_db::find_account(pool, root_account_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .and_then(|a| a.default_locale);
        let mapped_lang = map_canvas_pg_locale(default_locale.as_deref().unwrap_or("en"));
        let pg_lang = if let Some(lang) = mapped_lang {
            let supported = gio::supported_pg_ts_configs(pool)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            if supported.iter().any(|s| s == lang) {
                Some(lang)
            } else {
                None
            }
        } else {
            None
        };
        Some(
            gio::tokenize_outcome_search(pool, pg_lang, q)
                .await
                .map_err(|_| Fallback("graphql: db error"))?,
        )
    } else {
        None
    };

    let all_rows = gio::search_group_outcomes(
        pool,
        &group_ids,
        search_query,
        tokens.as_deref(),
    )
    .await
    .map_err(|_| Fallback("graphql: db error"))?;
    let total_count = all_rows.len() as i64;

    // `notImportedOutcomesCount(targetGroupId: $targetGroupId)`
    let not_imported_count: Value = if let Some(tgid) = target_group_id {
        if gio::outcome_group_exists(pool, tgid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            let source_oids: HashSet<i64> = gio::distinct_outcome_ids_in_groups(pool, &group_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
                .into_iter()
                .collect();
            let target_gids = gio::recursive_outcome_group_ids(pool, tgid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            let target_oids: HashSet<i64> =
                gio::distinct_outcome_ids_in_groups(pool, &target_gids)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
                    .into_iter()
                    .collect();
            let diff = source_oids.difference(&target_oids).count() as i64;
            json!(diff)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    let page = paginate_connection(&all_rows, Some(10), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_outcome_ids: Vec<i64> = {
        let mut v: Vec<i64> = page.edges.iter().map(|(_, r)| r.outcome_id).collect();
        v.sort_unstable();
        v.dedup();
        v
    };

    // Collect all Course / Account contexts needed for permissions + account_level_mastery_scales
    let mut course_ids: Vec<i64> = Vec::new();
    let mut account_ids: Vec<i64> = Vec::new();
    for (_, r) in &page.edges {
        match (r.outcome_context_type.as_deref(), r.outcome_context_id) {
            (Some("Course"), Some(cid)) => course_ids.push(cid),
            (Some("Account"), Some(aid)) => account_ids.push(aid),
            _ => {}
        }
        if !is_detail_query {
            match r.tag_context_type.as_str() {
                "Course" => course_ids.push(r.tag_context_id),
                "Account" => account_ids.push(r.tag_context_id),
                _ => {}
            }
        }
    }
    course_ids.sort_unstable();
    course_ids.dedup();
    account_ids.sort_unstable();
    account_ids.dedup();

    // Map course -> root_account_id and account -> root_account_id
    let mut course_root_map: HashMap<i64, i64> = HashMap::new();
    for &cid in &course_ids {
        if let Some(c) = or_db::find_course(pool, cid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            course_root_map.insert(cid, c.root_account_id);
            account_ids.push(c.account_id);
            account_ids.push(c.root_account_id);
        }
    }
    let mut acct_root_map: HashMap<i64, i64> = HashMap::new();
    for &aid in &account_ids {
        if let Some(a) = or_db::find_account(pool, aid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            acct_root_map.insert(aid, a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id));
        }
    }
    account_ids.sort_unstable();
    account_ids.dedup();

    let me = UserId(req.user_id);
    let mut perm = GqlPerm::load(
        &req.call,
        GroupScope {
            users: vec![me],
            courses: course_ids.iter().copied().map(CourseId).collect(),
            accounts: account_ids.iter().copied().map(AccountId).collect(),
            ..Default::default()
        },
        &OutcomesRubricsScope::default(),
    )
    .await?;

    // Check `account_level_mastery_scales` per distinct root account
    let mut mastery_scales_by_root: HashMap<i64, bool> = HashMap::new();
    let mut all_roots: Vec<i64> = course_root_map
        .values()
        .chain(acct_root_map.values())
        .copied()
        .collect();
    all_roots.sort_unstable();
    all_roots.dedup();
    for raid in all_roots {
        let enabled = perm
            .account_feature_enabled(raid, "account_level_mastery_scales")
            .await?;
        mastery_scales_by_root.insert(raid, enabled);
    }

    // Friendly descriptions loader (active Course or Account matching `outcomesContextType`/`Id`)
    let friendly_descs: HashMap<i64, (i64, Option<String>)> = if !page_outcome_ids.is_empty()
        && matches!(outcomes_ctx_type, "Course" | "Account")
        && outcomes_ctx_id > 0
    {
        let fd_site_enabled = perm
            .site_admin_feature_enabled("outcomes_friendly_description")
            .await?;
        if fd_site_enabled {
            let ctx_info: Option<(Option<i64>, i64, i64)> = if outcomes_ctx_type == "Course" {
                or_db::find_course(pool, outcomes_ctx_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
                    .filter(|c| c.workflow_state != "deleted")
                    .map(|c| (Some(c.id), c.account_id, c.root_account_id))
            } else {
                or_db::find_account(pool, outcomes_ctx_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
                    .filter(|a| a.workflow_state != "deleted")
                    .map(|a| {
                        (
                            None,
                            a.id,
                            a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id),
                        )
                    })
            };
            if let Some((c_opt, acct_id, root_id)) = ctx_info {
                if perm
                    .account_feature_enabled(root_id, "improved_outcomes_management")
                    .await?
                {
                    let chain = or_db::account_chain_ids(pool, acct_id)
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?;
                    gio::friendly_descriptions_with_id(pool, &chain, c_opt, &page_outcome_ids)
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?
                } else {
                    HashMap::new()
                }
            } else {
                HashMap::new()
            }
        } else {
            HashMap::new()
        }
    } else {
        HashMap::new()
    };

    // For SearchGroupOutcomesQuery: `canUnlink` batch data
    let (link_counts, alignments) = if !is_detail_query && !page_outcome_ids.is_empty() {
        let lc = gio::active_outcome_link_counts(pool, &page_outcome_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let al = gio::active_outcome_alignments(pool, &page_outcome_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        (lc, al)
    } else {
        (HashMap::new(), vec![])
    };

    // For GroupDetailWithSearchQuery: `isImported`
    let imported_set: HashSet<i64> = if include_is_imported && !page_outcome_ids.is_empty() {
        let norm_type = if outcomes_ctx_type.eq_ignore_ascii_case("course") {
            "Course"
        } else if outcomes_ctx_type.eq_ignore_ascii_case("account") {
            "Account"
        } else {
            outcomes_ctx_type
        };
        gio::imported_outcome_ids(pool, norm_type, outcomes_ctx_id, &page_outcome_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashSet::new()
    };

    let mut manage_global_cached: Option<bool> = None;
    let mut manage_course_cache: HashMap<i64, bool> = HashMap::new();
    let mut manage_account_cache: HashMap<i64, bool> = HashMap::new();

    let mut edges_json: Vec<Value> = Vec::with_capacity(page.edges.len());
    for (_, r) in &page.edges {
        let outcome_root = match (r.outcome_context_type.as_deref(), r.outcome_context_id) {
            (Some("Course"), Some(cid)) => course_root_map.get(&cid).copied(),
            (Some("Account"), Some(aid)) => acct_root_map.get(&aid).copied(),
            _ => None,
        };
        let alms_enabled = outcome_root
            .and_then(|rid| mastery_scales_by_root.get(&rid).copied())
            .unwrap_or(false);

        let crit = if alms_enabled {
            None
        } else {
            Some(parse_outcome_criterion(r.outcome_data.as_deref())?)
        };

        let fd_val = match friendly_descs.get(&r.outcome_id) {
            Some((fd_id, fd_desc)) => {
                let mut fdm = Map::new();
                fdm.insert("_id".into(), Value::String(fd_id.to_string()));
                fdm.insert("description".into(), opt_str(fd_desc.clone()));
                add_typename(&mut fdm, apollo, "OutcomeFriendlyDescription");
                Value::Object(fdm)
            }
            None => Value::Null,
        };

        let mut node = Map::new();
        node.insert("_id".into(), Value::String(r.outcome_id.to_string()));
        node.insert("description".into(), opt_str(r.outcome_description.clone()));
        node.insert(
            "title".into(),
            Value::String(r.outcome_short_description.clone()),
        );
        if !is_detail_query {
            node.insert("displayName".into(), opt_str(r.outcome_display_name.clone()));
        }
        if let Some(ref c) = crit {
            node.insert(
                "calculationMethod".into(),
                opt_str(r.outcome_calculation_method.clone()),
            );
            node.insert(
                "calculationInt".into(),
                r.outcome_calculation_int
                    .map(|n| json!(n))
                    .unwrap_or(Value::Null),
            );
            node.insert(
                "masteryPoints".into(),
                c.mastery_points.map(|p| json!(p)).unwrap_or(Value::Null),
            );
            let ratings_v: Vec<Value> = c
                .ratings
                .iter()
                .map(|(desc, pts)| {
                    let mut rm = Map::new();
                    rm.insert("description".into(), Value::String(desc.clone()));
                    rm.insert("points".into(), json!(*pts));
                    add_typename(&mut rm, apollo, "ProficiencyRating");
                    Value::Object(rm)
                })
                .collect();
            node.insert("ratings".into(), Value::Array(ratings_v));
        } else {
            node.insert("calculationMethod".into(), Value::Null);
            node.insert("calculationInt".into(), Value::Null);
            node.insert("masteryPoints".into(), Value::Null);
            node.insert("ratings".into(), Value::Null);
        }

        if is_detail_query {
            if include_is_imported {
                node.insert(
                    "isImported".into(),
                    Value::Bool(imported_set.contains(&r.outcome_id)),
                );
            }
            node.insert("friendlyDescription".into(), fd_val);
            add_typename(&mut node, apollo, "LearningOutcome");

            let mut em = Map::new();
            em.insert("_id".into(), Value::String(r.tag_id.to_string()));
            em.insert("node".into(), Value::Object(node));
            add_typename(&mut em, apollo, "ContentTag");
            edges_json.push(Value::Object(em));
        } else {
            // `canEdit`
            let can_edit = match (r.outcome_context_type.as_deref(), r.outcome_context_id) {
                (Some("Course"), Some(cid)) => {
                    if let Some(&cached) = manage_course_cache.get(&cid) {
                        cached
                    } else {
                        let v = perm.course_grants(cid, me, "manage_outcomes").await?;
                        manage_course_cache.insert(cid, v);
                        v
                    }
                }
                (Some("Account"), Some(aid)) => {
                    if let Some(&cached) = manage_account_cache.get(&aid) {
                        cached
                    } else {
                        let v = perm.account_grants(aid, me, "manage_outcomes").await?;
                        manage_account_cache.insert(aid, v);
                        v
                    }
                }
                (_, None) => {
                    if let Some(cached) = manage_global_cached {
                        cached
                    } else {
                        let v = perm.site_admin_grants(me, "manage_global_outcomes").await?;
                        manage_global_cached = Some(v);
                        v
                    }
                }
                _ => false,
            };
            let can_archive = r.outcome_context_type.as_deref() == Some(outcomes_ctx_type)
                && r.outcome_context_id == Some(outcomes_ctx_id);

            node.insert("canEdit".into(), Value::Bool(can_edit));
            node.insert("canArchive".into(), Value::Bool(can_archive));
            node.insert("contextType".into(), opt_str(r.outcome_context_type.clone()));
            node.insert(
                "contextId".into(),
                opt_str(r.outcome_context_id.map(|id| id.to_string())),
            );
            node.insert("friendlyDescription".into(), fd_val);
            add_typename(&mut node, apollo, "LearningOutcome");

            // `canUnlink`
            let can_manage_tag = match r.tag_context_type.as_str() {
                "LearningOutcomeGroup" => {
                    if let Some(cached) = manage_global_cached {
                        cached
                    } else {
                        let v = perm.site_admin_grants(me, "manage_global_outcomes").await?;
                        manage_global_cached = Some(v);
                        v
                    }
                }
                "Course" => {
                    if let Some(&cached) = manage_course_cache.get(&r.tag_context_id) {
                        cached
                    } else {
                        let v = perm
                            .course_grants(r.tag_context_id, me, "manage_outcomes")
                            .await?;
                        manage_course_cache.insert(r.tag_context_id, v);
                        v
                    }
                }
                "Account" => {
                    if let Some(&cached) = manage_account_cache.get(&r.tag_context_id) {
                        cached
                    } else {
                        let v = perm
                            .account_grants(r.tag_context_id, me, "manage_outcomes")
                            .await?;
                        manage_account_cache.insert(r.tag_context_id, v);
                        v
                    }
                }
                _ => false,
            };
            let can_destroy = {
                let count = link_counts
                    .get(&(
                        r.tag_context_type.clone(),
                        r.tag_context_id,
                        r.outcome_id,
                    ))
                    .copied()
                    .unwrap_or(0);
                if count > 1 {
                    true
                } else {
                    let native = r.outcome_context_type.as_deref()
                        == Some(r.tag_context_type.as_str())
                        && r.outcome_context_id == Some(r.tag_context_id);
                    let has_alignment = if native {
                        alignments.iter().any(|(oid, _, _)| *oid == r.outcome_id)
                    } else {
                        alignments.iter().any(|(oid, ct, cid)| {
                            *oid == r.outcome_id
                                && ct == &r.tag_context_type
                                && *cid == r.tag_context_id
                        })
                    };
                    !has_alignment
                }
            };
            let can_unlink = can_manage_tag && can_destroy;

            let mut em = Map::new();
            em.insert("canUnlink".into(), Value::Bool(can_unlink));
            em.insert("_id".into(), Value::String(r.tag_id.to_string()));
            em.insert("node".into(), Value::Object(node));
            em.insert(
                "group".into(),
                outcome_group_brief_json(r.group_id, &r.group_title, apollo),
            );
            add_typename(&mut em, apollo, "ContentTag");
            edges_json.push(Value::Object(em));
        }
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("endCursor".into(), opt_str(page.end_cursor));
    add_typename(&mut pi, apollo, "PageInfo");

    let mut outcomes_conn = Map::new();
    outcomes_conn.insert("pageInfo".into(), Value::Object(pi));
    outcomes_conn.insert("edges".into(), Value::Array(edges_json));
    add_typename(&mut outcomes_conn, apollo, "ContentTagConnection");

    let mut grp = Map::new();
    grp.insert("_id".into(), Value::String(group.id.to_string()));
    if is_detail_query {
        grp.insert("title".into(), Value::String(group.title));
        grp.insert("contextType".into(), opt_str(group.context_type));
        grp.insert(
            "contextId".into(),
            opt_str(group.context_id.map(|id| id.to_string())),
        );
    } else {
        grp.insert("description".into(), opt_str(group.description));
        grp.insert("title".into(), Value::String(group.title));
    }
    grp.insert("outcomesCount".into(), json!(total_count));
    grp.insert("notImportedOutcomesCount".into(), not_imported_count);
    grp.insert("outcomes".into(), Value::Object(outcomes_conn));
    add_typename(&mut grp, apollo, "LearningOutcomeGroup");

    let mut data = Map::new();
    data.insert("group".into(), Value::Object(grp));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 7. CourseRubricsQuery (53 reqs), SharedCourseRubricQuery (17), RubricQuery (1)
// ============================================================================

fn yaml_as_f64(v: &Yaml) -> Result<Option<f64>, Fallback> {
    match v {
        Yaml::Nil => Ok(None),
        Yaml::Int(n) => Ok(Some(*n as f64)),
        Yaml::Float(f) => Ok(Some(*f)),
        Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s)
            .map(Some)
            .map_err(|_| Fallback("graphql: rubric BigDecimal parse")),
        Yaml::Str(s) => Ok(s.parse::<f64>().ok()),
        _ => Ok(None),
    }
}

fn yaml_as_id_str(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

fn yaml_as_truthy(v: &Yaml) -> bool {
    match v {
        Yaml::Bool(b) => *b,
        Yaml::Nil => false,
        _ => true,
    }
}

struct ParsedRubricRating {
    id: String,
    description: String,
    long_description: Option<String>,
    points: f64,
}

struct ParsedRubricCriterion {
    id: String,
    description: Option<String>,
    long_description: Option<String>,
    points: Option<f64>,
    mastery_points: Option<f64>,
    learning_outcome_id: Option<String>,
    ignore_for_scoring: bool,
    criterion_use_range: bool,
    ratings: Vec<ParsedRubricRating>,
}

fn parse_rubric_criteria(data: Option<&str>) -> Result<Vec<ParsedRubricCriterion>, Fallback> {
    let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let doc = yaml::decode(raw).map_err(|_| Fallback("graphql: rubric data YAML decode"))?;
    let Some(arr) = doc.as_array() else {
        return match doc {
            Yaml::Nil => Ok(vec![]),
            _ => Err(Fallback("graphql: non-array rubric data")),
        };
    };
    let mut out = Vec::with_capacity(arr.len());
    for c in arr {
        let id = c.get("id").and_then(yaml_as_id_str).unwrap_or_default();
        let description = c.get("description").and_then(Yaml::as_str).map(str::to_string);
        let long_description = c
            .get("long_description")
            .and_then(Yaml::as_str)
            .map(str::to_string);
        let points = match c.get("points") {
            Some(v) => yaml_as_f64(v)?,
            None => None,
        };
        let mastery_points = match c.get("mastery_points") {
            Some(v) => yaml_as_f64(v)?,
            None => None,
        };
        let learning_outcome_id = c.get("learning_outcome_id").and_then(yaml_as_id_str);
        let ignore_for_scoring = c.get("ignore_for_scoring").is_some_and(yaml_as_truthy);
        let criterion_use_range = c.get("criterion_use_range").is_some_and(yaml_as_truthy);
        let mut ratings = Vec::new();
        if let Some(rarr) = c.get("ratings").and_then(Yaml::as_array) {
            for r in rarr {
                let rid = r.get("id").and_then(yaml_as_id_str).unwrap_or_default();
                let rdesc = r
                    .get("description")
                    .and_then(Yaml::as_str)
                    .unwrap_or("")
                    .to_string();
                let rldesc = r
                    .get("long_description")
                    .and_then(Yaml::as_str)
                    .map(str::to_string);
                let rpts = match r.get("points") {
                    Some(v) => yaml_as_f64(v)?.unwrap_or(0.0),
                    None => 0.0,
                };
                ratings.push(ParsedRubricRating {
                    id: rid,
                    description: rdesc,
                    long_description: rldesc,
                    points: rpts,
                });
            }
        }
        out.push(ParsedRubricCriterion {
            id,
            description,
            long_description,
            points,
            mastery_points,
            learning_outcome_id,
            ignore_for_scoring,
            criterion_use_range,
            ratings,
        });
    }
    Ok(out)
}

fn rubric_criterion_json(
    c: &ParsedRubricCriterion,
    outcomes_map: Option<&HashMap<i64, (Option<String>, String)>>,
    mode: u8, // 0 = CourseRubrics, 1 = SharedCourseRubric, 2 = RubricQuery
    apollo: bool,
) -> Value {
    let ratings_v: Vec<Value> = c
        .ratings
        .iter()
        .map(|r| {
            let mut rm = Map::new();
            rm.insert("description".into(), Value::String(r.description.clone()));
            rm.insert("longDescription".into(), opt_str(r.long_description.clone()));
            rm.insert("points".into(), json!(r.points));
            rm.insert("id".into(), Value::String(r.id.clone()));
            add_typename(&mut rm, apollo, "RubricRating");
            Value::Object(rm)
        })
        .collect();

    let outcome_v = || {
        c.learning_outcome_id
            .as_deref()
            .and_then(|s| s.parse::<i64>().ok())
            .and_then(|oid| outcomes_map.and_then(|m| m.get(&oid)))
            .map(|(dn, title)| {
                let mut om = Map::new();
                om.insert("displayName".into(), opt_str(dn.clone()));
                om.insert("title".into(), Value::String(title.clone()));
                add_typename(&mut om, apollo, "LearningOutcome");
                Value::Object(om)
            })
            .unwrap_or(Value::Null)
    };

    let mut cm = Map::new();
    cm.insert("id".into(), Value::String(c.id.clone()));
    cm.insert("ratings".into(), Value::Array(ratings_v));
    if mode == 1 {
        cm.insert("outcome".into(), outcome_v());
        cm.insert(
            "learningOutcomeId".into(),
            opt_str(c.learning_outcome_id.clone()),
        );
        cm.insert("ignoreForScoring".into(), Value::Bool(c.ignore_for_scoring));
        cm.insert(
            "masteryPoints".into(),
            c.mastery_points.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        cm.insert(
            "points".into(),
            c.points.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        cm.insert("longDescription".into(), opt_str(c.long_description.clone()));
        cm.insert("description".into(), opt_str(c.description.clone()));
        cm.insert(
            "criterionUseRange".into(),
            Value::Bool(c.criterion_use_range),
        );
    } else if mode == 2 {
        cm.insert(
            "points".into(),
            c.points.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        cm.insert("longDescription".into(), opt_str(c.long_description.clone()));
        cm.insert("description".into(), opt_str(c.description.clone()));
        cm.insert(
            "criterionUseRange".into(),
            Value::Bool(c.criterion_use_range),
        );
        cm.insert(
            "learningOutcomeId".into(),
            opt_str(c.learning_outcome_id.clone()),
        );
        cm.insert("ignoreForScoring".into(), Value::Bool(c.ignore_for_scoring));
        cm.insert(
            "masteryPoints".into(),
            c.mastery_points.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        cm.insert("outcome".into(), outcome_v());
    } else {
        cm.insert(
            "points".into(),
            c.points.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        cm.insert("longDescription".into(), opt_str(c.long_description.clone()));
        cm.insert("description".into(), opt_str(c.description.clone()));
        cm.insert("ignoreForScoring".into(), Value::Bool(c.ignore_for_scoring));
        cm.insert(
            "learningOutcomeId".into(),
            opt_str(c.learning_outcome_id.clone()),
        );
        cm.insert(
            "criterionUseRange".into(),
            Value::Bool(c.criterion_use_range),
        );
    }
    add_typename(&mut cm, apollo, "RubricCriterion");
    Value::Object(cm)
}

async fn load_course_if_readable(req: &GqlRequest, raw_course_id: &str) -> Result<Option<or_db::CourseRow>, Fallback> {
    let cid = parse_relay_or_legacy_id(raw_course_id, "Course")
        .map_err(|_| Fallback("graphql: invalid courseId"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = or_db::find_course(pool, cid)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Ok(None);
    };
    let me = UserId(req.user_id);
    let mut perm = GqlPerm::load(
        &req.call,
        GroupScope {
            users: vec![me],
            courses: vec![CourseId(course.id)],
            accounts: vec![
                AccountId(course.account_id),
                AccountId(course.root_account_id),
            ],
            ..Default::default()
        },
        &OutcomesRubricsScope::default(),
    )
    .await?;
    if !perm.course_grants(course.id, me, "read").await? {
        return Ok(None);
    }
    Ok(Some(course))
}

async fn course_rubrics(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: CourseRubricsQuery missing courseId"));
    };
    let Some(course) = load_course_if_readable(req, &raw_cid).await? else {
        return null_field(req, "course");
    };
    let after = var_str(&req.variables, "after");
    let pool = req.call.ctx.app.db.default_pool();

    let rubrics = gio::bookmarked_rubrics_for_context(pool, "Course", course.id, None)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let page = paginate_connection(&rubrics, Some(100), after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_rids: Vec<i64> = page.edges.iter().map(|(_, r)| r.id).collect();
    let has_assoc_set = gio::rubric_ids_with_assignment_associations(pool, &page_rids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let mut nodes: Vec<Value> = Vec::with_capacity(page.edges.len());
    for (_, r) in &page.edges {
        let criteria = parse_rubric_criteria(r.data.as_deref())?;
        let criteria_v: Vec<Value> = criteria
            .iter()
            .map(|c| rubric_criterion_json(c, None, 0, apollo))
            .collect();
        let mut rm = Map::new();
        rm.insert("id".into(), Value::String(r.id.to_string()));
        rm.insert("buttonDisplay".into(), Value::String(r.button_display.clone()));
        rm.insert("criteriaCount".into(), json!(criteria.len() as i64));
        rm.insert("criteria".into(), Value::Array(criteria_v));
        rm.insert(
            "hasRubricAssociations".into(),
            Value::Bool(has_assoc_set.contains(&r.id)),
        );
        rm.insert("hidePoints".into(), Value::Bool(r.hide_points));
        rm.insert(
            "freeFormCriterionComments".into(),
            Value::Bool(r.free_form_criterion_comments.unwrap_or(false)),
        );
        rm.insert(
            "pointsPossible".into(),
            r.points_possible.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        rm.insert("ratingOrder".into(), Value::String(r.rating_order.clone()));
        rm.insert("title".into(), opt_str(r.title.clone()));
        rm.insert(
            "workflowState".into(),
            Value::String(r.workflow_state.clone()),
        );
        add_typename(&mut rm, apollo, "Rubric");
        nodes.push(Value::Object(rm));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("endCursor".into(), opt_str(page.end_cursor));
    add_typename(&mut pi, apollo, "PageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    add_typename(&mut conn, apollo, "RubricConnection");

    let mut cm = Map::new();
    cm.insert("rubricsConnection".into(), Value::Object(conn));
    add_typename(&mut cm, apollo, "Course");

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cm));
    Ok(req.call.json(data_response(data)))
}

async fn load_criterion_outcomes(
    pool: &PgPool,
    criteria: &[ParsedRubricCriterion],
) -> Result<HashMap<i64, (Option<String>, String)>, Fallback> {
    let mut oids: Vec<i64> = criteria
        .iter()
        .filter_map(|c| c.learning_outcome_id.as_deref()?.parse::<i64>().ok())
        .collect();
    oids.sort_unstable();
    oids.dedup();
    if oids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = or_db::outcomes_by_ids(pool, &oids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    Ok(rows
        .into_iter()
        .map(|o| (o.id, (o.display_name, o.short_description)))
        .collect())
}

async fn check_rubric_update_right(
    req: &GqlRequest,
    r: &RubricFullRow,
    perm: &mut GqlPerm<'_>,
) -> Result<bool, Fallback> {
    if r.read_only == Some(true) {
        return Ok(false);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let grading_count = gio::rubric_for_grading_association_count(pool, r.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if grading_count >= 2 {
        return Ok(false);
    }
    let me = UserId(req.user_id);
    match r.context_type.as_str() {
        "Course" => {
            Ok(perm
                .course_grants(r.context_id, me, "manage_assignments_edit")
                .await?
                || perm.course_grants(r.context_id, me, "manage_rubrics").await?)
        }
        "Account" => {
            Ok(perm
                .account_grants(r.context_id, me, "manage_assignments_edit")
                .await?
                || perm.account_grants(r.context_id, me, "manage_rubrics").await?)
        }
        _ => Ok(false),
    }
}

async fn shared_course_rubric(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: SharedCourseRubricQuery missing courseId"));
    };
    let Some(raw_rid) = var_id(&req.variables, "rubricId") else {
        return Err(Fallback("graphql: SharedCourseRubricQuery missing rubricId"));
    };
    let rid = parse_relay_or_legacy_id(&raw_rid, "Rubric")
        .map_err(|_| Fallback("graphql: SharedCourseRubricQuery invalid rubricId"))?;
    let Some(course) = load_course_if_readable(req, &raw_cid).await? else {
        return null_field(req, "course");
    };
    let pool = req.call.ctx.app.db.default_pool();

    let rubrics = gio::bookmarked_rubrics_for_context(pool, "Course", course.id, Some(rid))
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    // If `restrict_quantitative_data` is enabled on the course, `RubricAssociation#hide_points(user)`
    // checks extra student/observer rules; fall back in that rare case.
    let me = UserId(req.user_id);
    let mut perm = GqlPerm::load(
        &req.call,
        GroupScope {
            users: vec![me],
            courses: vec![CourseId(course.id)],
            accounts: vec![
                AccountId(course.account_id),
                AccountId(course.root_account_id),
            ],
            ..Default::default()
        },
        &OutcomesRubricsScope::default(),
    )
    .await?;

    let mut nodes: Vec<Value> = Vec::with_capacity(rubrics.len());
    for r in &rubrics {
        // Ensure we have perm loaded for `r.context_id` if rubric lives in an Account!
        if r.context_type != "Course" || r.context_id != course.id {
            return Err(Fallback("graphql: SharedCourseRubricQuery non-course rubric context"));
        }
        let has_assoc = gio::rubric_ids_with_assignment_associations(pool, &[r.id])
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .contains(&r.id);
        let ra_opt = gio::rubric_association_for_context(pool, r.id, &r.context_type, r.context_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let ra_val = match ra_opt {
            Some(ra) => {
                // Check `restrict_quantitative_data` if hide_points is false
                let course_target = Target::load(
                    &perm.env,
                    canvas_db::feature_flags::ContextRef::Course(course.id),
                )
                .await
                .map_err(|_| Fallback("graphql: flag load"))?;
                if let Some(t) = course_target {
                    if perm
                        .env
                        .feature_enabled(&t, "restrict_quantitative_data")
                        .await
                        .unwrap_or(false)
                    {
                        return Err(Fallback("graphql: restrict_quantitative_data rubric"));
                    }
                }
                let mut ram = Map::new();
                ram.insert("associationId".into(), Value::String(ra.association_id.to_string()));
                ram.insert("associationType".into(), Value::String(ra.association_type));
                ram.insert("hidePoints".into(), Value::Bool(ra.hide_points.unwrap_or(false)));
                ram.insert(
                    "hideScoreTotal".into(),
                    Value::Bool(ra.hide_score_total.unwrap_or(false)),
                );
                ram.insert(
                    "hideOutcomeResults".into(),
                    Value::Bool(ra.hide_outcome_results.unwrap_or(false)),
                );
                ram.insert("id".into(), Value::String(ra.id.to_string()));
                ram.insert(
                    "useForGrading".into(),
                    Value::Bool(ra.use_for_grading.unwrap_or(false)),
                );
                add_typename(&mut ram, apollo, "RubricAssociation");
                Value::Object(ram)
            }
            None => Value::Null,
        };
        let unassessed = if r.workflow_state == "draft" {
            true
        } else {
            gio::rubric_is_unassessed(pool, r.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        };
        let can_update = check_rubric_update_right(req, r, &mut perm).await?;
        let criteria = parse_rubric_criteria(r.data.as_deref())?;
        let outcomes_map = load_criterion_outcomes(pool, &criteria).await?;
        let criteria_v: Vec<Value> = criteria
            .iter()
            .map(|c| rubric_criterion_json(c, Some(&outcomes_map), 1, apollo))
            .collect();

        let mut rm = Map::new();
        rm.insert("id".into(), Value::String(r.id.to_string()));
        rm.insert("title".into(), opt_str(r.title.clone()));
        rm.insert("hasRubricAssociations".into(), Value::Bool(has_assoc));
        rm.insert("rubricAssociationForContext".into(), ra_val);
        rm.insert("buttonDisplay".into(), Value::String(r.button_display.clone()));
        rm.insert("ratingOrder".into(), Value::String(r.rating_order.clone()));
        rm.insert(
            "freeFormCriterionComments".into(),
            Value::Bool(r.free_form_criterion_comments.unwrap_or(false)),
        );
        rm.insert(
            "workflowState".into(),
            Value::String(r.workflow_state.clone()),
        );
        rm.insert(
            "pointsPossible".into(),
            r.points_possible.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        rm.insert("unassessed".into(), Value::Bool(unassessed));
        rm.insert("canUpdateRubric".into(), Value::Bool(can_update));
        rm.insert("criteria".into(), Value::Array(criteria_v));
        add_typename(&mut rm, apollo, "Rubric");
        nodes.push(Value::Object(rm));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    add_typename(&mut conn, apollo, "RubricConnection");

    let mut cm = Map::new();
    cm.insert("rubricsConnection".into(), Value::Object(conn));
    add_typename(&mut cm, apollo, "Course");

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cm));
    Ok(req.call.json(data_response(data)))
}

async fn rubric_preview(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return Err(Fallback("graphql: RubricQuery missing id"));
    };
    let rid = parse_relay_or_legacy_id(&raw_id, "Rubric")
        .map_err(|_| Fallback("graphql: RubricQuery invalid id"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(r) = or_writes::find_rubric_full(pool, rid)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "rubric");
    };
    let me = UserId(req.user_id);
    let can_read = match r.context_type.as_str() {
        "Course" => {
            let Some(c) = or_db::find_course(pool, r.context_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return null_field(req, "rubric");
            };
            let mut perm = GqlPerm::load(
                &req.call,
                GroupScope {
                    users: vec![me],
                    courses: vec![CourseId(c.id)],
                    accounts: vec![AccountId(c.account_id), AccountId(c.root_account_id)],
                    ..Default::default()
                },
                &OutcomesRubricsScope::default(),
            )
            .await?;
            let mut ok = false;
            for right in ["read", "read_rubrics", "manage_rubrics", "manage_assignments_edit", "manage"] {
                if perm.course_grants(c.id, me, right).await? {
                    ok = true;
                    break;
                }
            }
            ok
        }
        "Account" => {
            let mut perm = GqlPerm::load(
                &req.call,
                GroupScope {
                    users: vec![me],
                    accounts: vec![AccountId(r.context_id)],
                    ..Default::default()
                },
                &OutcomesRubricsScope::default(),
            )
            .await?;
            let mut ok = false;
            for right in ["read", "read_rubrics", "manage_rubrics", "manage_assignments_edit", "manage"] {
                if perm.account_grants(r.context_id, me, right).await? {
                    ok = true;
                    break;
                }
            }
            ok
        }
        _ => return Err(Fallback("graphql: RubricQuery unknown context_type")),
    };
    if !can_read {
        return null_field(req, "rubric");
    }

    let criteria = parse_rubric_criteria(r.data.as_deref())?;
    let outcomes_map = load_criterion_outcomes(pool, &criteria).await?;
    let criteria_v: Vec<Value> = criteria
        .iter()
        .map(|c| rubric_criterion_json(c, Some(&outcomes_map), 2, apollo))
        .collect();

    let mut rm = Map::new();
    rm.insert("buttonDisplay".into(), Value::String(r.button_display));
    rm.insert("criteria".into(), Value::Array(criteria_v));
    rm.insert("hidePoints".into(), Value::Bool(r.hide_points));
    rm.insert("title".into(), opt_str(r.title));
    rm.insert("ratingOrder".into(), Value::String(r.rating_order));
    rm.insert(
        "freeFormCriterionComments".into(),
        Value::Bool(r.free_form_criterion_comments.unwrap_or(false)),
    );
    add_typename(&mut rm, apollo, "Rubric");

    let mut data = Map::new();
    data.insert("rubric".into(), Value::Object(rm));
    Ok(req.call.json(data_response(data)))
}

async fn get_course_proficiency_ratings(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseID") else {
        return Err(Fallback(
            "graphql: GetCourseProficiencyRatings missing courseID",
        ));
    };
    let Some(course) = load_course_if_readable(req, &raw_cid).await? else {
        return null_field(req, "course");
    };
    let cursor = var_str(&req.variables, "cursor");
    let pool = req.call.ctx.app.db.default_pool();

    let mut resolved = None;
    if let Some(p) = or_db::find_outcome_proficiency(pool, "Course", course.id, true)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        let ratings = or_db::proficiency_ratings(pool, p.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        resolved = Some(ratings);
    } else {
        let chain = or_db::account_chain_ids(pool, course.account_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        for &aid in &chain {
            if let Some(p) = or_db::find_outcome_proficiency(pool, "Account", aid, true)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            {
                let ratings = or_db::proficiency_ratings(pool, p.id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?;
                resolved = Some(ratings);
                break;
            }
        }
        if resolved.is_none() {
            if let Some(&root_id) = chain.last() {
                let perm = GqlPerm::load(
                    &req.call,
                    GroupScope {
                        users: vec![UserId(req.user_id)],
                        accounts: vec![AccountId(root_id)],
                        ..Default::default()
                    },
                    &OutcomesRubricsScope::default(),
                )
                .await?;
                if perm
                    .account_feature_enabled(root_id, "account_level_mastery_scales")
                    .await?
                {
                    let (_, ratings) = or_writes::find_or_create_default_outcome_proficiency(
                        pool,
                        "Account",
                        root_id,
                        root_id,
                        req.call.ctx.clock.now_naive(),
                    )
                    .await
                    .map_err(|_| Fallback("graphql: create default proficiency error"))?;
                    resolved = Some(ratings);
                }
            }
        }
    }

    let op_val = match resolved {
        Some(ratings) => {
            let page = paginate_connection(&ratings, None, cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
            let mut pi = Map::new();
            pi.insert("endCursor".into(), opt_str(page.end_cursor));
            pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
            add_typename(&mut pi, apollo, "PageInfo");

            let nodes: Vec<Value> = page
                .edges
                .iter()
                .map(|(_, r)| {
                    let mut rm = Map::new();
                    rm.insert("_id".into(), Value::String(r.id.to_string()));
                    rm.insert("color".into(), Value::String(r.color.clone()));
                    rm.insert("description".into(), Value::String(r.description.clone()));
                    rm.insert("mastery".into(), Value::Bool(r.mastery));
                    rm.insert("points".into(), json!(r.points));
                    add_typename(&mut rm, apollo, "ProficiencyRating");
                    Value::Object(rm)
                })
                .collect();

            let mut conn = Map::new();
            conn.insert("pageInfo".into(), Value::Object(pi));
            conn.insert("nodes".into(), Value::Array(nodes));
            add_typename(&mut conn, apollo, "ProficiencyRatingConnection");

            let mut opm = Map::new();
            opm.insert("proficiencyRatingsConnection".into(), Value::Object(conn));
            add_typename(&mut opm, apollo, "OutcomeProficiency");
            Value::Object(opm)
        }
        None => Value::Null,
    };

    let mut cm = Map::new();
    cm.insert("outcomeProficiency".into(), op_val);
    add_typename(&mut cm, apollo, "Course");

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cm));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 13-15. GetAddressBookRecipientsWithCommonCourses (53),
//        GetInboxAddressBookRecipients (2), GetTotalRecipients (10)
// ============================================================================

async fn get_address_book_recipients(
    req: &GqlRequest,
    with_common_courses: bool,
    include_sis: bool,
    apollo: bool,
) -> Outcome {
    let Some(raw_user_id) = var_id(&req.variables, "userID") else {
        return Err(Fallback("graphql: address book missing userID"));
    };
    let Some(target_user_id) = parse_legacy_id(&raw_user_id) else {
        return Err(Fallback("graphql: address book non-numeric userID"));
    };
    if target_user_id != req.user_id {
        return Err(Fallback("graphql: address book other user"));
    }

    let after_user = var_str(&req.variables, "afterUser").filter(|s| !s.is_empty());
    let after_context = var_str(&req.variables, "afterContext").filter(|s| !s.is_empty());
    if after_user.is_some() || after_context.is_some() {
        return Err(Fallback("graphql: address book paginated cursor"));
    }

    let raw_context = var_str(&req.variables, "context");
    let raw_search = var_str(&req.variables, "search");
    let Some(course_context_code) = var_str(&req.variables, "courseContextCode") else {
        return Err(Fallback("graphql: address book missing courseContextCode"));
    };

    let Some(res) = crate::routes::inbox::address_book::search_for_graphql(
        &req.call,
        req.user_id,
        raw_context,
        raw_search,
    )
    .await?
    else {
        let mut um = Map::new();
        um.insert("id".into(), Value::String(encode_relay_id("User", req.user_id)));
        um.insert("recipients".into(), Value::Null);
        add_typename(&mut um, apollo, "User");
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(um));
        return Ok(req.call.json(data_response(data)));
    };

    if res.contexts.len() > 20 || res.users.len() > 20 {
        return Err(Fallback("graphql: address book >20 items"));
    }

    let pool = req.call.ctx.app.db.default_pool();
    let user_ids: Vec<i64> = res.users.iter().map(|u| u.user.id).collect();

    // Optional sisId when @include(if: true)
    let sis_by_user: HashMap<i64, String> = if include_sis {
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await
            .map_err(|_| Fallback("graphql: site_admin lookup"))?
            .ok_or(Fallback("graphql: no site admin"))?
            .id;
        let fenv = Env {
            pool,
            registry: &req.call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(res.root.id),
            local: req.call.ctx.app.test_mode,
        };
        let sa_target = Target::account(&fenv, site_admin)
            .await
            .map_err(|_| Fallback("graphql: flag target error"))?;
        let flag_on = fenv
            .feature_enabled(&sa_target, "inbox_sis_id_for_duplicates")
            .await
            .map_err(|_| Fallback("graphql: flag eval error"))?;
        if !flag_on {
            HashMap::new()
        } else {
            let found = or_db::active_sis_user_ids(pool, res.root.id, &user_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            if found.is_empty() {
                HashMap::new()
            } else {
                let mut perm = GqlPerm::load(
                    &req.call,
                    GroupScope::default(),
                    &OutcomesRubricsScope::default(),
                )
                .await?;
                let can_root_sis = perm
                    .account_grants(res.root.id, UserId(req.user_id), "read_sis")
                    .await?
                    || perm
                        .account_grants(res.root.id, UserId(req.user_id), "manage_sis")
                        .await?;
                if !can_root_sis {
                    return Err(Fallback("graphql: address book sisId non-root check"));
                }
                found
            }
        }
    } else {
        HashMap::new()
    };

    // Common courses enrollments per user
    let mut enrs_by_user: HashMap<i64, Vec<gio::CommonCourseEnrollmentRow>> = HashMap::new();
    if with_common_courses && !res.users.is_empty() {
        let mut all_course_ids: Vec<i64> = Vec::new();
        for entry in &res.users {
            for &cid in entry.common.courses.keys() {
                if cid > 0 {
                    all_course_ids.push(cid);
                }
            }
        }
        all_course_ids.sort_unstable();
        all_course_ids.dedup();
        if !all_course_ids.is_empty() {
            let rows = gio::enrollments_with_courses_for_users(pool, &user_ids, &all_course_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            for row in rows {
                enrs_by_user.entry(row.user_id).or_default().push(row);
            }
        }
    }

    // observerEnrollmentsConnection(contextCode: $courseContextCode)
    let observer_course_id: Option<i64> = course_context_code
        .strip_prefix("course_")
        .and_then(parse_legacy_id);
    let show_observers = match observer_course_id {
        Some(cid) => {
            if inbox_store::find_course(pool, cid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
                .is_some()
            {
                gio::user_is_course_instructor(pool, cid, req.user_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
            } else {
                false
            }
        }
        None => false,
    };
    let mut obs_by_user: HashMap<i64, Vec<gio::ObserverEnrollmentAssociatedRow>> = HashMap::new();
    if show_observers {
        if let Some(cid) = observer_course_id {
            let obs_rows = gio::course_observer_enrollments_for_users(pool, cid, &user_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            for r in obs_rows {
                obs_by_user.entry(r.user_id).or_default().push(r);
            }
        }
    }

    // Build contextsConnection
    let ctx_nodes: Vec<Value> = res
        .contexts
        .iter()
        .map(|ctx| {
            let mut m = Map::new();
            m.insert(
                "id".into(),
                Value::String(
                    ctx.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
            );
            m.insert(
                "name".into(),
                Value::String(
                    ctx.get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
            );
            if with_common_courses {
                let uc = match ctx.get("user_count").and_then(Value::as_i64) {
                    Some(n) => json!(n),
                    None => Value::Null,
                };
                m.insert("userCount".into(), uc);
            }
            add_typename(&mut m, apollo, "MessageableContext");
            Value::Object(m)
        })
        .collect();
    let mut ctx_pi = Map::new();
    ctx_pi.insert("endCursor".into(), Value::Null);
    ctx_pi.insert("hasNextPage".into(), Value::Bool(false));
    add_typename(&mut ctx_pi, apollo, "PageInfo");
    let mut ctx_conn = Map::new();
    ctx_conn.insert("nodes".into(), Value::Array(ctx_nodes));
    ctx_conn.insert("pageInfo".into(), Value::Object(ctx_pi));
    add_typename(&mut ctx_conn, apollo, "MessageableContextConnection");

    // Build usersConnection
    let user_nodes: Vec<Value> = res
        .users
        .iter()
        .map(|entry| {
            let u = &entry.user;
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(u.id.to_string()));
            m.insert(
                "id".into(),
                Value::String(encode_relay_id("MessageableUser", u.id)),
            );
            m.insert(
                "name".into(),
                Value::String(u.name.clone().unwrap_or_default()),
            );
            m.insert("shortName".into(), user_short_name_val(u));
            m.insert("pronouns".into(), user_pronouns_val(u, res.can_add_pronouns));
            if include_sis {
                m.insert("sisId".into(), opt_str(sis_by_user.get(&u.id).cloned()));
            }
            if with_common_courses {
                let user_common_cids: HashSet<i64> = entry
                    .common
                    .courses
                    .keys()
                    .copied()
                    .filter(|&cid| cid > 0)
                    .collect();
                let cnodes: Vec<Value> = enrs_by_user
                    .get(&u.id)
                    .map(|list| {
                        list.iter()
                            .filter(|e| user_common_cids.contains(&e.course_id))
                            .map(|e| {
                                let mut cm = Map::new();
                                cm.insert("name".into(), opt_str(e.course_name.clone()));
                                cm.insert(
                                    "id".into(),
                                    Value::String(encode_relay_id("Course", e.course_id)),
                                );
                                cm.insert("_id".into(), Value::String(e.course_id.to_string()));
                                add_typename(&mut cm, apollo, "Course");

                                let mut em = Map::new();
                                em.insert("_id".into(), Value::String(e.id.to_string()));
                                em.insert(
                                    "id".into(),
                                    Value::String(encode_relay_id("Enrollment", e.id)),
                                );
                                em.insert("state".into(), Value::String(e.workflow_state.clone()));
                                em.insert("type".into(), Value::String(e.kind.clone()));
                                em.insert("course".into(), Value::Object(cm));
                                add_typename(&mut em, apollo, "Enrollment");
                                Value::Object(em)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut cconn = Map::new();
                cconn.insert("nodes".into(), Value::Array(cnodes));
                add_typename(&mut cconn, apollo, "EnrollmentConnection");
                m.insert("commonCoursesConnection".into(), Value::Object(cconn));
            }
            let obs_val = if show_observers {
                let onodes: Vec<Value> = obs_by_user
                    .get(&u.id)
                    .map(|list| {
                        list.iter()
                            .map(|r| {
                                let mut au = Map::new();
                                au.insert(
                                    "_id".into(),
                                    Value::String(r.associated_user_id.to_string()),
                                );
                                au.insert("name".into(), opt_str(r.associated_user_name.clone()));
                                add_typename(&mut au, apollo, "User");

                                let mut em = Map::new();
                                em.insert("associatedUser".into(), Value::Object(au));
                                add_typename(&mut em, apollo, "Enrollment");
                                Value::Object(em)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut oconn = Map::new();
                oconn.insert("nodes".into(), Value::Array(onodes));
                add_typename(&mut oconn, apollo, "EnrollmentConnection");
                Value::Object(oconn)
            } else {
                Value::Null
            };
            m.insert("observerEnrollmentsConnection".into(), obs_val);
            add_typename(&mut m, apollo, "MessageableUser");
            Value::Object(m)
        })
        .collect();

    let mut usr_pi = Map::new();
    usr_pi.insert("endCursor".into(), Value::Null);
    usr_pi.insert("hasNextPage".into(), Value::Bool(false));
    add_typename(&mut usr_pi, apollo, "PageInfo");
    let mut usr_conn = Map::new();
    usr_conn.insert("nodes".into(), Value::Array(user_nodes));
    usr_conn.insert("pageInfo".into(), Value::Object(usr_pi));
    add_typename(&mut usr_conn, apollo, "MessageableUserConnection");

    let mut rec = Map::new();
    rec.insert("sendMessagesAll".into(), Value::Bool(res.send_messages_all));
    rec.insert("contextsConnection".into(), Value::Object(ctx_conn));
    rec.insert("usersConnection".into(), Value::Object(usr_conn));
    add_typename(&mut rec, apollo, "Recipients");

    let mut um = Map::new();
    um.insert("id".into(), Value::String(encode_relay_id("User", req.user_id)));
    um.insert("recipients".into(), Value::Object(rec));
    add_typename(&mut um, apollo, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(um));
    Ok(req.call.json(data_response(data)))
}

async fn get_total_recipients(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(raw_user_id) = var_id(&req.variables, "userID") else {
        return Err(Fallback("graphql: GetTotalRecipients missing userID"));
    };
    let Some(target_user_id) = parse_legacy_id(&raw_user_id) else {
        return Err(Fallback("graphql: GetTotalRecipients non-numeric userID"));
    };
    if target_user_id != req.user_id {
        return Err(Fallback("graphql: GetTotalRecipients other user"));
    }

    let context = var_str(&req.variables, "context");
    let count = crate::routes::inbox::address_book::total_recipients_for_graphql(
        &req.call,
        req.user_id,
        context,
    )
    .await?;

    let mut um = Map::new();
    um.insert("id".into(), Value::String(encode_relay_id("User", req.user_id)));
    um.insert("totalRecipients".into(), json!(count));
    add_typename(&mut um, apollo, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(um));
    Ok(req.call.json(data_response(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_distinct() {
        let h = hashes();
        let all = [
            &h.get_conversations_plain,
            &h.get_conversations_apollo,
            &h.get_conv_messages_plain,
            &h.get_conv_messages_apollo,
            &h.reply_conv_plain,
            &h.reply_conv_apollo,
            &h.update_conv_parts_plain,
            &h.update_conv_parts_apollo,
            &h.user_inbox_labels_plain,
            &h.user_inbox_labels_apollo,
            &h.outcomes_child_groups_plain,
            &h.outcomes_child_groups_apollo,
            &h.outcomes_find_groups_plain,
            &h.outcomes_find_groups_apollo,
            &h.search_group_outcomes_plain,
            &h.search_group_outcomes_apollo,
            &h.group_detail_search_plain,
            &h.group_detail_search_apollo,
            &h.course_rubrics_plain,
            &h.course_rubrics_apollo,
            &h.shared_course_rubric_plain,
            &h.shared_course_rubric_apollo,
            &h.rubric_preview_plain,
            &h.rubric_preview_apollo,
            &h.course_proficiency_plain,
            &h.course_proficiency_apollo,
            &h.addr_common_no_sis_plain,
            &h.addr_common_no_sis_apollo,
            &h.addr_common_sis_plain,
            &h.addr_common_sis_apollo,
            &h.addr_plain_no_sis,
            &h.addr_apollo_no_sis,
            &h.addr_plain_sis,
            &h.addr_apollo_sis,
            &h.total_recipients_plain,
            &h.total_recipients_apollo,
        ];
        let set: HashSet<&String> = all.into_iter().collect();
        assert_eq!(set.len(), 36);
    }

    #[test]
    fn parses_default_outcome_criterion() {
        let c = parse_outcome_criterion(None).unwrap();
        assert_eq!(c.mastery_points, Some(3.0));
        assert_eq!(c.ratings.len(), 3);
        assert_eq!(c.ratings[0].0, "Exceeds Expectations");
        assert_eq!(c.ratings[0].1, 5.0);
    }
}
