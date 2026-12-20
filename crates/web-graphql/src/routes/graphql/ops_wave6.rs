//! Wave 6 GraphQL operations owned by the `graphql-rest` worker.
//!
//! 1. `GetRecentGrades`
//! 2. `GetUserGroups`
//! 3. `ExternalTools`
//! 4. `GetUserEnrollments`
//! 5. `GetUserConversations`
//! 6. `ObserversForStudents`
//! 7. `UpsertCustomGradingStatusMutation`
//! 8. `DeleteCustomGradingStatusMutation`
//! 9. `SpeedGraderLegacy_CreateCommentBankItem`
//! 10. `SpeedGraderLegacy_UpdateCommentBankItem`
//! 11. `SpeedGraderLegacy_DeleteCommentBankItem`
//! 12. `SetAssignmentPostPolicy`
//! 13. `UpdateRubricArchivedState`
//! 14. `UpdateLearnerDashboardTabSelection`
//! 15. `UpdateWidgetDashboardLayout`
//! 16. `UpdateAnnouncementReadState`
//! 17. `AcceptEnrollmentInvitation`
//! 18. `RejectEnrollmentInvitation`
//! 20. `SetOverrideStatusMutation`

use super::variables::required_variable;
use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_rows as adb;
use canvas_db::dashboard_rows as ddb;
use canvas_db::discussions_store::{self as dstore, TopicParticipantUpsert};
use canvas_db::graphql_dashboard as gdb_dash;
use canvas_db::graphql_grading as ggdb;
use canvas_db::graphql_inbox_outcomes as gio;
use canvas_db::graphql_rows as gdb;
use canvas_db::graphql_wave6 as gw6;
use canvas_db::graphql_w12_writes as gw12;
use canvas_db::inbox_store::{self, ConversationRow, ConversationScope, FilterMode, UserBrief};
use canvas_flags::Target;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby_job, shard_id_from_default};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDateTime, TimeDelta};
use serde_json::{Map, Value, json};

use crate::after_write::RubyError;
use crate::api::Fallback;
use crate::routes::enrollments::current_state::{BasedOnDate, Stored, state_based_on_date};
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{prepared_find_id, prepared_root_id, 
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_relay_id, root_field_error, iso8601, opt_iso8601,
    paginate_connection, var_bool, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};

// ============================================================================
// Canonical query / mutation documents (plain + Apollo)
// ============================================================================

const DOC_RECENT_GRADES_PLAIN: &str = r#"
  query GetRecentGrades(
    $userId: ID!
    $first: Int
    $after: String
    $courseFilter: String
    $observedUserId: ID
  ) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        courseWorkSubmissionsConnection(
          first: $first
          after: $after
          onlyGradedOrWithFeedback: true
          courseFilter: $courseFilter
          observedUserId: $observedUserId
        ) {
          nodes {
            _id
            score
            grade
            excused
            submittedAt
            gradedAt
            state
            assignment {
              _id
              name
              htmlUrl
              pointsPossible
              gradingType
              submissionTypes
              quiz {
                _id
                title
              }
              discussion {
                _id
                title
              }
              course {
                _id
                name
                courseCode
              }
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
            totalCount
          }
        }
      }
    }
  }
"#;

const DOC_RECENT_GRADES_APOLLO: &str = r#"
  query GetRecentGrades(
    $userId: ID!
    $first: Int
    $after: String
    $courseFilter: String
    $observedUserId: ID
  ) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        courseWorkSubmissionsConnection(
          first: $first
          after: $after
          onlyGradedOrWithFeedback: true
          courseFilter: $courseFilter
          observedUserId: $observedUserId
        ) {
          nodes {
            _id
            score
            grade
            excused
            submittedAt
            gradedAt
            state
            assignment {
              _id
              name
              htmlUrl
              pointsPossible
              gradingType
              submissionTypes
              quiz {
                _id
                title
                __typename
              }
              discussion {
                _id
                title
                __typename
              }
              course {
                _id
                name
                courseCode
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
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

const DOC_USER_GROUPS_PLAIN: &str = r#"
  query GetUserGroups($userID: ID!) {
    legacyNode(_id: $userID, type: User) {
      ...UserGroups
    }
  }
  fragment UserGroups on User {
    groups {
      _id
      name
    }
  }
"#;

const DOC_USER_GROUPS_APOLLO: &str = r#"
  query GetUserGroups($userID: ID!) {
    legacyNode(_id: $userID, type: User) {
      ...UserGroups
      __typename
    }
  }
  fragment UserGroups on User {
    groups {
      _id
      name
      __typename
    }
    __typename
  }
"#;

const DOC_EXTERNAL_TOOLS_PLAIN: &str = r#"
  query ExternalTools($courseID: ID!) {
    course(id: $courseID) {
      externalToolsConnection(filter: {placement: homework_submission}) {
        nodes {
          ...ExternalTool
        }
      }
    }
  }
  fragment ExternalTool on ExternalTool {
    _id
    description
    name
    settings {
      iconUrl
    }
  }
"#;

const DOC_EXTERNAL_TOOLS_APOLLO: &str = r#"
  query ExternalTools($courseID: ID!) {
    course(id: $courseID) {
      externalToolsConnection(filter: {placement: homework_submission}) {
        nodes {
          ...ExternalTool
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment ExternalTool on ExternalTool {
    _id
    description
    name
    settings {
      iconUrl
      __typename
    }
    __typename
  }
"#;

const DOC_USER_ENROLLMENTS_PLAIN: &str = r#"
  query GetUserEnrollments($userId: ID!) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        enrollments(currentOnly: true, orderBy: ["courses.name", "courses.id"]) {
          course {
            _id
            name
            term {
              _id
              name
            }
          }
          type
        }
      }
    }
  }
"#;

const DOC_USER_ENROLLMENTS_APOLLO: &str = r#"
  query GetUserEnrollments($userId: ID!) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        enrollments(currentOnly: true, orderBy: ["courses.name", "courses.id"]) {
          course {
            _id
            name
            term {
              _id
              name
              __typename
            }
            __typename
          }
          type
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_USER_CONVERSATIONS_PLAIN: &str = r#"
  query GetUserConversations($userId: ID!, $first: Int!, $scope: String) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        conversationsConnection(first: $first, scope: $scope) {
          nodes {
            conversation {
              _id
              subject
              updatedAt
              conversationMessagesConnection(first: 1) {
                nodes {
                  _id
                  body
                  createdAt
                  author {
                    _id
                    name
                    avatarUrl
                  }
                }
              }
              conversationParticipantsConnection {
                nodes {
                  user {
                    _id
                    name
                    avatarUrl
                  }
                }
              }
            }
            workflowState
          }
        }
      }
    }
  }
"#;

const DOC_USER_CONVERSATIONS_APOLLO: &str = r#"
  query GetUserConversations($userId: ID!, $first: Int!, $scope: String) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        conversationsConnection(first: $first, scope: $scope) {
          nodes {
            conversation {
              _id
              subject
              updatedAt
              conversationMessagesConnection(first: 1) {
                nodes {
                  _id
                  body
                  createdAt
                  author {
                    _id
                    name
                    avatarUrl
                    __typename
                  }
                  __typename
                }
                __typename
              }
              conversationParticipantsConnection {
                nodes {
                  user {
                    _id
                    name
                    avatarUrl
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            workflowState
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

const DOC_OBSERVERS_FOR_STUDENTS_PLAIN: &str = r#"
  query ObserversForStudents($courseId: ID!, $studentIds: [ID!], $cursor: String) {
    course(id: $courseId) {
      enrollmentsConnection(first: 100, after: $cursor, filter: {associatedUserIds: $studentIds, types: ObserverEnrollment}) {
        nodes {
          _id
          type
          user {
            _id
            name
            sortableName
          }
          associatedUser {
            _id
          }
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_OBSERVERS_FOR_STUDENTS_APOLLO: &str = r#"
  query ObserversForStudents($courseId: ID!, $studentIds: [ID!], $cursor: String) {
    course(id: $courseId) {
      enrollmentsConnection(first: 100, after: $cursor, filter: {associatedUserIds: $studentIds, types: ObserverEnrollment}) {
        nodes {
          _id
          type
          user {
            _id
            name
            sortableName
            __typename
          }
          associatedUser {
            _id
            __typename
          }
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

const DOC_UPSERT_CUSTOM_GRADING_STATUS_PLAIN: &str = r#"
  mutation UpsertCustomGradingStatusMutation($id: ID, $color: String!, $name: String!) {
    upsertCustomGradeStatus(input: {id: $id, color: $color, name: $name}) {
      customGradeStatus {
        id: _id
        name
        color
        icon
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_UPSERT_CUSTOM_GRADING_STATUS_APOLLO: &str = r#"
  mutation UpsertCustomGradingStatusMutation($id: ID, $color: String!, $name: String!) {
    upsertCustomGradeStatus(input: {id: $id, color: $color, name: $name}) {
      customGradeStatus {
        id: _id
        name
        color
        icon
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

const DOC_DELETE_CUSTOM_GRADING_STATUS_PLAIN: &str = r#"
  mutation DeleteCustomGradingStatusMutation($id: ID!) {
    deleteCustomGradeStatus(input: {id: $id}) {
      customGradeStatusId
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_DELETE_CUSTOM_GRADING_STATUS_APOLLO: &str = r#"
  mutation DeleteCustomGradingStatusMutation($id: ID!) {
    deleteCustomGradeStatus(input: {id: $id}) {
      customGradeStatusId
      errors {
        attribute
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_CREATE_COMMENT_BANK_ITEM_PLAIN: &str = r#"
  mutation SpeedGraderLegacy_CreateCommentBankItem($courseId: ID!, $comment: String!) {
    createCommentBankItem(input: { courseId: $courseId, comment: $comment }) {
      commentBankItem {
        id: _id
        comment
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_CREATE_COMMENT_BANK_ITEM_APOLLO: &str = r#"
  mutation SpeedGraderLegacy_CreateCommentBankItem($courseId: ID!, $comment: String!) {
    createCommentBankItem(input: { courseId: $courseId, comment: $comment }) {
      commentBankItem {
        id: _id
        comment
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

const DOC_UPDATE_COMMENT_BANK_ITEM_PLAIN: &str = r#"
  mutation SpeedGraderLegacy_UpdateCommentBankItem($id: ID!, $comment: String!) {
    updateCommentBankItem(input: {id: $id, comment: $comment}) {
      commentBankItem {
        id: _id
        comment
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_UPDATE_COMMENT_BANK_ITEM_APOLLO: &str = r#"
  mutation SpeedGraderLegacy_UpdateCommentBankItem($id: ID!, $comment: String!) {
    updateCommentBankItem(input: {id: $id, comment: $comment}) {
      commentBankItem {
        id: _id
        comment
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

const DOC_DELETE_COMMENT_BANK_ITEM_PLAIN: &str = r#"
  mutation SpeedGraderLegacy_DeleteCommentBankItem($id: ID!) {
    deleteCommentBankItem(input: {id: $id}) {
      commentBankItemId
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_DELETE_COMMENT_BANK_ITEM_APOLLO: &str = r#"
  mutation SpeedGraderLegacy_DeleteCommentBankItem($id: ID!) {
    deleteCommentBankItem(input: {id: $id}) {
      commentBankItemId
      errors {
        attribute
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_SET_ASSIGNMENT_POST_POLICY_PLAIN: &str = r#"
  mutation SetAssignmentPostPolicy($assignmentId: ID!, $postManually: Boolean!, $postCommentsAt: String, $postGradesAt: String) {
    setAssignmentPostPolicy(input: {assignmentId: $assignmentId, postManually: $postManually, postCommentsAt: $postCommentsAt, postGradesAt: $postGradesAt}) {
      postPolicy {
        postManually
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_SET_ASSIGNMENT_POST_POLICY_APOLLO: &str = r#"
  mutation SetAssignmentPostPolicy($assignmentId: ID!, $postManually: Boolean!, $postCommentsAt: String, $postGradesAt: String) {
    setAssignmentPostPolicy(input: {assignmentId: $assignmentId, postManually: $postManually, postCommentsAt: $postCommentsAt, postGradesAt: $postGradesAt}) {
      postPolicy {
        postManually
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

/// Every `SetAssignmentPostPolicyPayload` field the resolver answers, so a
/// client may select any of them (`postPolicy._id` included).
const DOC_SET_ASSIGNMENT_POST_POLICY_FULL: &str = r#"
  mutation SetAssignmentPostPolicy($assignmentId: ID!, $postManually: Boolean!, $postCommentsAt: String, $postGradesAt: String) {
    setAssignmentPostPolicy(input: {assignmentId: $assignmentId, postManually: $postManually, postCommentsAt: $postCommentsAt, postGradesAt: $postGradesAt}) {
      postPolicy {
        _id
        postManually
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

const DOC_UPDATE_RUBRIC_ARCHIVED_STATE_PLAIN: &str = r#"
  mutation UpdateRubricArchivedState($id: ID!, $archived: Boolean!) {
    updateRubricArchivedState(input: {id: $id, archived: $archived}) {
      rubric {
        _id
        workflowState
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_UPDATE_RUBRIC_ARCHIVED_STATE_APOLLO: &str = r#"
  mutation UpdateRubricArchivedState($id: ID!, $archived: Boolean!) {
    updateRubricArchivedState(input: {id: $id, archived: $archived}) {
      rubric {
        _id
        workflowState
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

const DOC_UPDATE_LEARNER_DASHBOARD_TAB_PLAIN: &str = r#"
  mutation UpdateLearnerDashboardTabSelection($tab: LearnerDashboardTabType!) {
    updateLearnerDashboardTabSelection(input: {tab: $tab}) {
      tab
      errors {
        message
      }
    }
  }
"#;

const DOC_UPDATE_LEARNER_DASHBOARD_TAB_APOLLO: &str = r#"
  mutation UpdateLearnerDashboardTabSelection($tab: LearnerDashboardTabType!) {
    updateLearnerDashboardTabSelection(input: {tab: $tab}) {
      tab
      errors {
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_UPDATE_WIDGET_DASHBOARD_LAYOUT_PLAIN: &str = r#"
  mutation UpdateWidgetDashboardLayout($layout: String!) {
    updateWidgetDashboardLayout(input: {layout: $layout}) {
      layout
      errors {
        message
      }
    }
  }
"#;

const DOC_UPDATE_WIDGET_DASHBOARD_LAYOUT_APOLLO: &str = r#"
  mutation UpdateWidgetDashboardLayout($layout: String!) {
    updateWidgetDashboardLayout(input: {layout: $layout}) {
      layout
      errors {
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_UPDATE_ANNOUNCEMENT_READ_STATE_PLAIN: &str = r#"
  mutation UpdateAnnouncementReadState($discussionTopicId: ID!, $read: Boolean!) {
    updateDiscussionReadState(input: {
      discussionTopicId: $discussionTopicId
      read: $read
    }) {
      discussionTopic {
        _id
      }
    }
  }
"#;

const DOC_UPDATE_ANNOUNCEMENT_READ_STATE_APOLLO: &str = r#"
  mutation UpdateAnnouncementReadState($discussionTopicId: ID!, $read: Boolean!) {
    updateDiscussionReadState(input: {
      discussionTopicId: $discussionTopicId
      read: $read
    }) {
      discussionTopic {
        _id
        __typename
      }
      __typename
    }
  }
"#;

const DOC_ACCEPT_ENROLLMENT_INVITATION_PLAIN: &str = r#"
  mutation AcceptEnrollmentInvitation($enrollmentUuid: String!) {
    acceptEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
        course {
          id
          name
        }
      }
      errors {
        message
      }
    }
  }
"#;

const DOC_ACCEPT_ENROLLMENT_INVITATION_APOLLO: &str = r#"
  mutation AcceptEnrollmentInvitation($enrollmentUuid: String!) {
    acceptEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
        course {
          id
          name
          __typename
        }
        __typename
      }
      errors {
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_REJECT_ENROLLMENT_INVITATION_PLAIN: &str = r#"
  mutation RejectEnrollmentInvitation($enrollmentUuid: String!) {
    rejectEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
      }
      errors {
        message
      }
    }
  }
"#;

const DOC_REJECT_ENROLLMENT_INVITATION_APOLLO: &str = r#"
  mutation RejectEnrollmentInvitation($enrollmentUuid: String!) {
    rejectEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
        __typename
      }
      errors {
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_SET_OVERRIDE_STATUS_PLAIN: &str = r#"
  mutation SetOverrideStatusMutation(
    $customGradeStatusId: ID
    $enrollmentId: ID!
    $gradingPeriodId: ID
  ) {
    setOverrideStatus(
      input: {
        customGradeStatusId: $customGradeStatusId
        enrollmentId: $enrollmentId
        gradingPeriodId: $gradingPeriodId
      }
    ) {
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_SET_OVERRIDE_STATUS_APOLLO: &str = r#"
  mutation SetOverrideStatusMutation(
    $customGradeStatusId: ID
    $enrollmentId: ID!
    $gradingPeriodId: ID
  ) {
    setOverrideStatus(
      input: {
        customGradeStatusId: $customGradeStatusId
        enrollmentId: $enrollmentId
        gradingPeriodId: $gradingPeriodId
      }
    ) {
      errors {
        attribute
        message
        __typename
      }
      __typename
    }
  }
"#;

const DOC_CREATE_STUDENT_SUBMISSION_COMMENT_PLAIN: &str = r#"
  mutation CreateStudentSubmissionComment(
    $id: ID!
    $submissionAttempt: Int!
    $comment: String!
    $fileIds: [ID!]
    $mediaObjectId: ID
    $mediaObjectType: String
    $reviewerSubmissionId: ID
  ) {
    createSubmissionComment(
      input: {
        submissionId: $id
        attempt: $submissionAttempt
        comment: $comment
        fileIds: $fileIds
        mediaObjectId: $mediaObjectId
        mediaObjectType: $mediaObjectType
        reviewerSubmissionId: $reviewerSubmissionId
      }
    ) {
      submissionComment {
        ...SubmissionHtmlComment
      }
      errors {
        ...StudentAssignmentError
      }
    }
  }
  fragment StudentAssignmentError on ValidationError {
    attribute
    message
  }
  fragment SubmissionHtmlComment on SubmissionComment {
    _id
    attachments {
      ...SubmissionCommentFile
    }
    author {
      ...SubmissionCommentAuthor
    }
    htmlComment
    mediaObject {
      ...MediaObject
    }
    read
    updatedAt
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
    }
    mediaTracks {
      ...MediaTrack
    }
    mediaType
    title
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
  }
  fragment SubmissionCommentAuthor on User {
    avatarUrl
    shortName
  }
  fragment SubmissionCommentFile on File {
    _id
    displayName
    id
    mimeClass
    url
  }
"#;

const DOC_CREATE_STUDENT_SUBMISSION_COMMENT_APOLLO: &str = r#"
  mutation CreateStudentSubmissionComment(
    $id: ID!
    $submissionAttempt: Int!
    $comment: String!
    $fileIds: [ID!]
    $mediaObjectId: ID
    $mediaObjectType: String
    $reviewerSubmissionId: ID
  ) {
    createSubmissionComment(
      input: {
        submissionId: $id
        attempt: $submissionAttempt
        comment: $comment
        fileIds: $fileIds
        mediaObjectId: $mediaObjectId
        mediaObjectType: $mediaObjectType
        reviewerSubmissionId: $reviewerSubmissionId
      }
    ) {
      submissionComment {
        ...SubmissionHtmlComment
        __typename
      }
      errors {
        ...StudentAssignmentError
        __typename
      }
      __typename
    }
  }
  fragment StudentAssignmentError on ValidationError {
    attribute
    message
    __typename
  }
  fragment SubmissionHtmlComment on SubmissionComment {
    _id
    attachments {
      ...SubmissionCommentFile
      __typename
    }
    author {
      ...SubmissionCommentAuthor
      __typename
    }
    htmlComment
    mediaObject {
      ...MediaObject
      __typename
    }
    read
    updatedAt
    __typename
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
      __typename
    }
    mediaTracks {
      ...MediaTrack
      __typename
    }
    mediaType
    title
    __typename
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
    __typename
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
    __typename
  }
  fragment SubmissionCommentAuthor on User {
    avatarUrl
    shortName
    __typename
  }
  fragment SubmissionCommentFile on File {
    _id
    displayName
    id
    mimeClass
    url
    __typename
  }
"#;

const DOC_SUBMISSION_DETAILS_PLAIN: &str = r#"
  query GetSubmissionDetails($submissionId: ID!) {
    legacyNode(_id: $submissionId, type: Submission) {
      ... on Submission {
        _id
        rubricAssessmentsConnection(first: 1) {
          nodes {
            _id
            score
            assessmentRatings {
              _id
              criterion {
                _id
                description
                longDescription
                points
              }
              description
              points
              comments
              commentsHtml
            }
          }
        }
        recentCommentsConnection: commentsConnection(first: 5, sortOrder: desc, filter: {allComments: true}) {
          nodes {
            _id
            comment
            htmlComment
            author {
              _id
              name
            }
            createdAt
          }
        }
        allCommentsConnection: commentsConnection(first: 1, filter: {allComments: true}) {
          pageInfo {
            totalCount
          }
        }
      }
    }
  }
"#;

const DOC_SUBMISSION_DETAILS_APOLLO: &str = r#"
  query GetSubmissionDetails($submissionId: ID!) {
    legacyNode(_id: $submissionId, type: Submission) {
      ... on Submission {
        _id
        rubricAssessmentsConnection(first: 1) {
          nodes {
            _id
            score
            assessmentRatings {
              _id
              criterion {
                _id
                description
                longDescription
                points
                __typename
              }
              description
              points
              comments
              commentsHtml
              __typename
            }
            __typename
          }
          __typename
        }
        recentCommentsConnection: commentsConnection(first: 5, sortOrder: desc, filter: {allComments: true}) {
          nodes {
            _id
            comment
            htmlComment
            author {
              _id
              name
              __typename
            }
            createdAt
            __typename
          }
          __typename
        }
        allCommentsConnection: commentsConnection(first: 1, filter: {allComments: true}) {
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

struct Wave6Hashes {
    recent_grades_plain: String,
    recent_grades_apollo: String,
    user_groups_plain: String,
    user_groups_apollo: String,
    external_tools_plain: String,
    external_tools_apollo: String,
    user_enrollments_plain: String,
    user_enrollments_apollo: String,
    user_conversations_plain: String,
    user_conversations_apollo: String,
    observers_for_students_plain: String,
    observers_for_students_apollo: String,
    upsert_custom_status_plain: String,
    upsert_custom_status_apollo: String,
    delete_custom_status_plain: String,
    delete_custom_status_apollo: String,
    create_comment_bank_plain: String,
    create_comment_bank_apollo: String,
    update_comment_bank_plain: String,
    update_comment_bank_apollo: String,
    delete_comment_bank_plain: String,
    delete_comment_bank_apollo: String,
    set_assignment_post_policy_plain: String,
    set_assignment_post_policy_apollo: String,
    set_assignment_post_policy_full: String,
    update_rubric_archived_plain: String,
    update_rubric_archived_apollo: String,
    update_learner_tab_plain: String,
    update_learner_tab_apollo: String,
    update_widget_layout_plain: String,
    update_widget_layout_apollo: String,
    update_announcement_read_plain: String,
    update_announcement_read_apollo: String,
    accept_enrollment_invite_plain: String,
    accept_enrollment_invite_apollo: String,
    reject_enrollment_invite_plain: String,
    reject_enrollment_invite_apollo: String,
    set_override_status_plain: String,
    set_override_status_apollo: String,
    create_student_sub_comment_plain: String,
    create_student_sub_comment_apollo: String,
    create_inbox_sub_comment: String,
    submission_details_plain: String,
    submission_details_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Wave6Hashes {
    static H: OnceLock<Wave6Hashes> = OnceLock::new();
    H.get_or_init(|| Wave6Hashes {
        recent_grades_plain: doc_hash(DOC_RECENT_GRADES_PLAIN),
        recent_grades_apollo: doc_hash(DOC_RECENT_GRADES_APOLLO),
        user_groups_plain: doc_hash(DOC_USER_GROUPS_PLAIN),
        user_groups_apollo: doc_hash(DOC_USER_GROUPS_APOLLO),
        external_tools_plain: doc_hash(DOC_EXTERNAL_TOOLS_PLAIN),
        external_tools_apollo: doc_hash(DOC_EXTERNAL_TOOLS_APOLLO),
        user_enrollments_plain: doc_hash(DOC_USER_ENROLLMENTS_PLAIN),
        user_enrollments_apollo: doc_hash(DOC_USER_ENROLLMENTS_APOLLO),
        user_conversations_plain: doc_hash(DOC_USER_CONVERSATIONS_PLAIN),
        user_conversations_apollo: doc_hash(DOC_USER_CONVERSATIONS_APOLLO),
        observers_for_students_plain: doc_hash(DOC_OBSERVERS_FOR_STUDENTS_PLAIN),
        observers_for_students_apollo: doc_hash(DOC_OBSERVERS_FOR_STUDENTS_APOLLO),
        upsert_custom_status_plain: doc_hash(DOC_UPSERT_CUSTOM_GRADING_STATUS_PLAIN),
        upsert_custom_status_apollo: doc_hash(DOC_UPSERT_CUSTOM_GRADING_STATUS_APOLLO),
        delete_custom_status_plain: doc_hash(DOC_DELETE_CUSTOM_GRADING_STATUS_PLAIN),
        delete_custom_status_apollo: doc_hash(DOC_DELETE_CUSTOM_GRADING_STATUS_APOLLO),
        create_comment_bank_plain: doc_hash(DOC_CREATE_COMMENT_BANK_ITEM_PLAIN),
        create_comment_bank_apollo: doc_hash(DOC_CREATE_COMMENT_BANK_ITEM_APOLLO),
        update_comment_bank_plain: doc_hash(DOC_UPDATE_COMMENT_BANK_ITEM_PLAIN),
        update_comment_bank_apollo: doc_hash(DOC_UPDATE_COMMENT_BANK_ITEM_APOLLO),
        delete_comment_bank_plain: doc_hash(DOC_DELETE_COMMENT_BANK_ITEM_PLAIN),
        delete_comment_bank_apollo: doc_hash(DOC_DELETE_COMMENT_BANK_ITEM_APOLLO),
        set_assignment_post_policy_plain: doc_hash(DOC_SET_ASSIGNMENT_POST_POLICY_PLAIN),
        set_assignment_post_policy_apollo: doc_hash(DOC_SET_ASSIGNMENT_POST_POLICY_APOLLO),
        set_assignment_post_policy_full: doc_hash(DOC_SET_ASSIGNMENT_POST_POLICY_FULL),
        update_rubric_archived_plain: doc_hash(DOC_UPDATE_RUBRIC_ARCHIVED_STATE_PLAIN),
        update_rubric_archived_apollo: doc_hash(DOC_UPDATE_RUBRIC_ARCHIVED_STATE_APOLLO),
        update_learner_tab_plain: doc_hash(DOC_UPDATE_LEARNER_DASHBOARD_TAB_PLAIN),
        update_learner_tab_apollo: doc_hash(DOC_UPDATE_LEARNER_DASHBOARD_TAB_APOLLO),
        update_widget_layout_plain: doc_hash(DOC_UPDATE_WIDGET_DASHBOARD_LAYOUT_PLAIN),
        update_widget_layout_apollo: doc_hash(DOC_UPDATE_WIDGET_DASHBOARD_LAYOUT_APOLLO),
        update_announcement_read_plain: doc_hash(DOC_UPDATE_ANNOUNCEMENT_READ_STATE_PLAIN),
        update_announcement_read_apollo: doc_hash(DOC_UPDATE_ANNOUNCEMENT_READ_STATE_APOLLO),
        accept_enrollment_invite_plain: doc_hash(DOC_ACCEPT_ENROLLMENT_INVITATION_PLAIN),
        accept_enrollment_invite_apollo: doc_hash(DOC_ACCEPT_ENROLLMENT_INVITATION_APOLLO),
        reject_enrollment_invite_plain: doc_hash(DOC_REJECT_ENROLLMENT_INVITATION_PLAIN),
        reject_enrollment_invite_apollo: doc_hash(DOC_REJECT_ENROLLMENT_INVITATION_APOLLO),
        set_override_status_plain: doc_hash(DOC_SET_OVERRIDE_STATUS_PLAIN),
        set_override_status_apollo: doc_hash(DOC_SET_OVERRIDE_STATUS_APOLLO),
        create_student_sub_comment_plain: doc_hash(DOC_CREATE_STUDENT_SUBMISSION_COMMENT_PLAIN),
        create_student_sub_comment_apollo: doc_hash(DOC_CREATE_STUDENT_SUBMISSION_COMMENT_APOLLO),
        create_inbox_sub_comment: doc_hash(include_str!("docs/create_inbox_submission_comment.graphql")),
        submission_details_plain: doc_hash(DOC_SUBMISSION_DETAILS_PLAIN),
        submission_details_apollo: doc_hash(DOC_SUBMISSION_DETAILS_APOLLO),
    })
}

// ============================================================================
// Dispatcher
// ============================================================================

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    let dh = req.doc_hash;
    match req.op_name {
        "GetRecentGrades" => {
            if dh == h.recent_grades_plain {
                Some(resolver!(handle_get_recent_grades, false))
            } else if dh == h.recent_grades_apollo {
                Some(resolver!(handle_get_recent_grades, true))
            } else {
                None
            }
        }
        "GetUserGroups" => {
            if dh == h.user_groups_plain {
                Some(resolver!(handle_get_user_groups, false))
            } else if dh == h.user_groups_apollo {
                Some(resolver!(handle_get_user_groups, true))
            } else {
                None
            }
        }
        "ExternalTools" => {
            if dh == h.external_tools_plain {
                Some(resolver!(handle_external_tools, false))
            } else if dh == h.external_tools_apollo {
                Some(resolver!(handle_external_tools, true))
            } else {
                None
            }
        }
        "GetUserEnrollments" => {
            if dh == h.user_enrollments_plain {
                Some(resolver!(handle_get_user_enrollments, false))
            } else if dh == h.user_enrollments_apollo {
                Some(resolver!(handle_get_user_enrollments, true))
            } else {
                None
            }
        }
        "GetUserConversations" => {
            if dh == h.user_conversations_plain {
                Some(resolver!(handle_get_user_conversations, false))
            } else if dh == h.user_conversations_apollo {
                Some(resolver!(handle_get_user_conversations, true))
            } else {
                None
            }
        }
        "ObserversForStudents" => {
            if dh == h.observers_for_students_plain {
                Some(resolver!(handle_observers_for_students, false))
            } else if dh == h.observers_for_students_apollo {
                Some(resolver!(handle_observers_for_students, true))
            } else {
                None
            }
        }
        "UpsertCustomGradingStatusMutation" => {
            if dh == h.upsert_custom_status_plain {
                Some(resolver!(handle_upsert_custom_grading_status, false))
            } else if dh == h.upsert_custom_status_apollo {
                Some(resolver!(handle_upsert_custom_grading_status, true))
            } else {
                None
            }
        }
        "DeleteCustomGradingStatusMutation" => {
            if dh == h.delete_custom_status_plain {
                Some(resolver!(handle_delete_custom_grading_status, false))
            } else if dh == h.delete_custom_status_apollo {
                Some(resolver!(handle_delete_custom_grading_status, true))
            } else {
                None
            }
        }
        "SpeedGraderLegacy_CreateCommentBankItem" => {
            if dh == h.create_comment_bank_plain {
                Some(resolver!(handle_create_comment_bank_item, false))
            } else if dh == h.create_comment_bank_apollo {
                Some(resolver!(handle_create_comment_bank_item, true))
            } else {
                None
            }
        }
        "SpeedGraderLegacy_UpdateCommentBankItem" => {
            if dh == h.update_comment_bank_plain {
                Some(resolver!(handle_update_comment_bank_item, false))
            } else if dh == h.update_comment_bank_apollo {
                Some(resolver!(handle_update_comment_bank_item, true))
            } else {
                None
            }
        }
        "SpeedGraderLegacy_DeleteCommentBankItem" => {
            if dh == h.delete_comment_bank_plain {
                Some(resolver!(handle_delete_comment_bank_item, false))
            } else if dh == h.delete_comment_bank_apollo {
                Some(resolver!(handle_delete_comment_bank_item, true))
            } else {
                None
            }
        }
        "SetAssignmentPostPolicy" => {
            if dh == h.set_assignment_post_policy_plain {
                Some(resolver!(handle_set_assignment_post_policy, false, false))
            } else if dh == h.set_assignment_post_policy_apollo {
                Some(resolver!(handle_set_assignment_post_policy, true, false))
            } else if dh == h.set_assignment_post_policy_full {
                Some(resolver!(handle_set_assignment_post_policy, true, true))
            } else {
                None
            }
        }
        "UpdateRubricArchivedState" => {
            if dh == h.update_rubric_archived_plain {
                Some(resolver!(handle_update_rubric_archived_state, false))
            } else if dh == h.update_rubric_archived_apollo {
                Some(resolver!(handle_update_rubric_archived_state, true))
            } else {
                None
            }
        }
        "UpdateLearnerDashboardTabSelection" => {
            if dh == h.update_learner_tab_plain {
                Some(resolver!(handle_update_learner_dashboard_tab_selection, false))
            } else if dh == h.update_learner_tab_apollo {
                Some(resolver!(handle_update_learner_dashboard_tab_selection, true))
            } else {
                None
            }
        }
        "UpdateWidgetDashboardLayout" => {
            if dh == h.update_widget_layout_plain {
                Some(resolver!(handle_update_widget_dashboard_layout, false))
            } else if dh == h.update_widget_layout_apollo {
                Some(resolver!(handle_update_widget_dashboard_layout, true))
            } else {
                None
            }
        }
        "UpdateAnnouncementReadState" => {
            if dh == h.update_announcement_read_plain {
                Some(resolver!(handle_update_announcement_read_state, false))
            } else if dh == h.update_announcement_read_apollo {
                Some(resolver!(handle_update_announcement_read_state, true))
            } else {
                None
            }
        }
        "AcceptEnrollmentInvitation" => {
            if dh == h.accept_enrollment_invite_plain {
                Some(resolver!(handle_accept_enrollment_invitation, false))
            } else if dh == h.accept_enrollment_invite_apollo {
                Some(resolver!(handle_accept_enrollment_invitation, true))
            } else {
                None
            }
        }
        "RejectEnrollmentInvitation" => {
            if dh == h.reject_enrollment_invite_plain {
                Some(resolver!(handle_reject_enrollment_invitation, false))
            } else if dh == h.reject_enrollment_invite_apollo {
                Some(resolver!(handle_reject_enrollment_invitation, true))
            } else {
                None
            }
        }
        "SetOverrideStatusMutation" => {
            if dh == h.set_override_status_plain {
                Some(resolver!(handle_set_override_status, false))
            } else if dh == h.set_override_status_apollo {
                Some(resolver!(handle_set_override_status, true))
            } else {
                None
            }
        }
        "CreateStudentSubmissionComment" => {
            if dh == h.create_student_sub_comment_plain {
                Some(resolver!(handle_create_student_submission_comment, false, CommentDoc::Student))
            } else if dh == h.create_student_sub_comment_apollo {
                Some(resolver!(handle_create_student_submission_comment, true, CommentDoc::Student))
            } else {
                None
            }
        }
        "CreateInboxSubmissionComment" if dh == h.create_inbox_sub_comment => {
            Some(resolver!(handle_create_student_submission_comment, true, CommentDoc::Inbox))
        }
        "GetSubmissionDetails" => {
            if dh == h.submission_details_plain {
                Some(resolver!(handle_get_submission_details, false))
            } else if dh == h.submission_details_apollo {
                Some(resolver!(handle_get_submission_details, true))
            } else {
                None
            }
        }
        _ => None,
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

const VALID_SUBMISSION_TYPES: &[&str] = &[
    "online_quiz",
    "none",
    "on_paper",
    "discussion_topic",
    "external_tool",
    "online_upload",
    "online_text_entry",
    "online_url",
    "media_recording",
    "attendance",
    "not_graded",
    "basic_lti_launch",
    "student_annotation",
    "wiki_page",
];

fn add_typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

fn parse_legacy_id(s: &str) -> Option<i64> {
    let trimmed = s.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<i64>().ok()
}

fn parse_ruby_to_i(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let mut end = 0usize;
    for (i, b) in trimmed.bytes().enumerate() {
        if i == 0 && (b == b'+' || b == b'-') {
            end = 1;
        } else if b.is_ascii_digit() {
            end = i + 1;
        } else {
            break;
        }
    }
    trimmed[..end].parse::<i64>().unwrap_or(0)
}

fn opt_str(v: Option<String>) -> Value {
    v.map(Value::String).unwrap_or(Value::Null)
}

fn opt_f64(v: Option<f64>) -> Value {
    v.and_then(serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

fn f64_val(v: Option<f64>) -> Value {
    v.and_then(serde_json::Number::from_f64)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `Enrollment#state_based_on_date`, recalculating a stale state first.
async fn enrollment_state_based_on_date(
    req: &GqlRequest,
    enrollment_id: i64,
    wf_state: &str,
    es_state: Option<&str>,
    es_restricted: Option<bool>,
    es_state_is_current: Option<bool>,
    es_access_is_current: Option<bool>,
    es_state_valid_until: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<BasedOnDate, Fallback> {
    let stored = Stored {
        state: es_state,
        restricted_access: es_restricted,
        state_is_current: es_state_is_current,
        access_is_current: es_access_is_current,
        state_valid_until: es_state_valid_until.map(Into::into),
    };
    state_based_on_date(req.call.ctx.app.db.default_pool(), enrollment_id, wf_state, stored, now).await
}

pub(super) async fn current_course_ids_for_dashboard(
    req: &GqlRequest,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let rows = gdb_dash::dashboard_enrollments_for_user(pool, user_id)
        .await
        .map_err(db_err)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let root_id = req.call.ctx.domain_root_account.id;
    let student_only = !gdb_dash::user_has_non_student_role_in_root(pool, user_id, root_id)
        .await
        .map_err(db_err)?;

    let mut course_ids = Vec::new();
    let mut seen = HashSet::new();
    // `Course#elementary_homeroom_course?` = `homeroom_course? && account.enable_as_k5_account?`
    let k5_homeroom_courses: HashSet<i64> = if student_only {
        let h_cids: Vec<CourseId> = rows
            .iter()
            .filter(|r| r.course_horizon != Some(true) && r.course_homeroom == Some(true))
            .map(|r| CourseId(r.course_id))
            .collect();
        if h_cids.is_empty() {
            HashSet::new()
        } else {
            let scope = GroupScope {
                courses: h_cids.clone(),
                ..Default::default()
            };
            let facts = load_groups(pool, &scope).await.map_err(db_err)?;
            let env = flag_env(&req.call).await?;
            let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
            flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    h_cids
                        .iter()
                        .filter(|cid| {
                            facts.courses.get(cid).is_some_and(|c| {
                                p.inherited_setting(c.account, "enable_as_k5_account", false).0
                            })
                        })
                        .map(|cid| cid.0)
                        .collect()
                })
                .await
                .map_err(db_err)?
        }
    } else {
        HashSet::new()
    };
    for r in &rows {
        if student_only && (r.course_horizon == Some(true) || k5_homeroom_courses.contains(&r.course_id)) {
            continue;
        }
        let based = enrollment_state_based_on_date(
            req,
            r.enrollment_id,
            &r.enrollment_workflow_state,
            r.es_state.as_deref(),
            r.es_restricted_access,
            r.es_state_is_current,
            r.es_access_is_current,
            r.es_state_valid_until,
            now,
        ).await?;
let state = based.effective.as_str();
        if r.course_workflow_state != "available" {
            continue;
        }
        let course_concluded = if r.course_workflow_state == "completed" {
            true
        } else if r.course_restrict_to_dates == Some(true) && r.course_conclude_at.is_some() {
            r.course_conclude_at.unwrap() < now
        } else if let Some(term_end) = r.term_end_at {
            term_end < now
        } else {
            false
        };
        if course_concluded {
            continue;
        }
        if matches!(state, "completed" | "rejected") {
            continue;
        }
        let es_pending = matches!(
            based.state.as_deref(),
            Some("pending_active" | "pending_invited" | "creation_pending")
        );
        if r.enrollment_workflow_state == "invited" || es_pending || state == "creation_pending" {
            continue;
        }
        let section_or_course_past = if let Some(sec_end) = r.section_end_at {
            sec_end < now
        } else if let Some(c_end) = r.course_conclude_at {
            c_end < now
        } else {
            false
        };
        if state == "active" && section_or_course_past {
            continue;
        }
        if r.enrollment_workflow_state == "inactive" || state == "inactive" {
            continue;
        }
        if seen.insert(r.course_id) {
            course_ids.push(r.course_id);
        }
    }
    Ok(course_ids)
}

async fn load_readable_course(
    req: &GqlRequest,
    course_id: i64,
) -> Result<Option<(gdb::CourseRow, Facts)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(None);
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return Ok(None);
    }
    Ok(Some((course, facts)))
}

async fn course_has_any_right(
    req: &GqlRequest,
    facts: &Facts,
    course_id: i64,
    rights: &[&str],
) -> Result<bool, Fallback> {
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(facts, f, now);
            facts
                .courses
                .get(&CourseId(course_id))
                .is_some_and(|c| rights.iter().any(|r| p.grants(c, Some(UserId(req.user_id)), r)))
        })
        .await
        .map_err(db_err)
}

fn parse_allowed_services(raw: Option<&str>) -> HashSet<String> {
    let Some(s) = raw else {
        return HashSet::new();
    };
    let mut set = HashSet::new();
    if let Ok(YVal::Hash(h)) | Ok(YVal::HashWithIndifferentAccess(h)) = yaml::decode(s) {
        for (k, v) in h {
            if let Some(ks) = k.as_str() {
                let truthy = match v {
                    YVal::Bool(b) => b,
                    YVal::Str(ref vs) => vs == "true" || vs == "1",
                    YVal::Int(n) => n != 0,
                    _ => false,
                };
                if truthy {
                    set.insert(ks.to_string());
                }
            }
        }
    } else {
        for part in s.split(',') {
            let p = part.trim();
            if !p.is_empty() {
                set.insert(p.to_string());
            }
        }
    }
    set
}

pub(super) async fn avatar_url_for_user(
    req: &GqlRequest,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    avatar_state: Option<&str>,
) -> Result<Option<String>, Fallback> {
    avatar_url_for_user_opt(req, None, avatar_image_url, avatar_image_source, avatar_state, true).await
}

pub(super) async fn avatar_url_for_user_opt(
    req: &GqlRequest,
    user_id: Option<i64>,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    avatar_state: Option<&str>,
    use_fallback: bool,
) -> Result<Option<String>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root_layout = canvas_db::accounts::layout(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?;
    let allowed = parse_allowed_services(
        root_layout
            .as_ref()
            .and_then(|a| a.allowed_services.as_deref()),
    );
    let avatars_allowed = allowed.contains("avatars");
    if !avatars_allowed {
        return Ok(None);
    }
    let setting = root_layout
        .as_ref()
        .and_then(|a| a.settings.as_deref())
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v| v.get("avatars").and_then(YVal::as_str).map(str::to_string))
        .unwrap_or_else(|| "enabled".to_string());
    if setting == "disabled" {
        return Ok(None);
    }
    let email = if avatar_image_source == Some("gravatar") {
        if let Some(uid) = user_id {
            canvas_db::graphql_people::primary_emails_for_users(pool, &[uid])
                .await
                .map_err(db_err)?
                .remove(&uid)
        } else {
            None
        }
    } else {
        None
    };
    let env = flag_env(&req.call).await?;
    let root_target = Target::account(&env, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?;
    let file_assoc = env
        .feature_enabled(&root_target, "file_association_access")
        .await
        .unwrap_or(false);
    super::ops_people::resolve_avatar_url(
        req,
        user_id.unwrap_or(0),
        avatar_image_url,
        avatar_image_source,
        avatar_state,
        avatars_allowed,
        &setting,
        use_fallback,
        email.as_deref(),
        file_assoc,
    )
    .await
}

fn graphql_exec_error(req: &GqlRequest, field: &str, message: &str) -> Outcome {
    if !req.raw_query.trim_start().starts_with("mutation") {
        return root_field_error(req, field, message);
    }
    // a mutation's `data` keeps any root `__typename` the document selects
    let error = super::helpers::error_at(&req.raw_query, &[field], message);
    let data = super::exec::select(&req.raw_query, &req.variables, &[], &json!({"__typename": "Mutation", field: null}))
        .map_err(Fallback::after_write)?;
    Ok(req.call.json(json!({"errors": [error], "data": data})))
}

/// `legacyNode(_id:, type: User)` of `target`, another user than the
/// viewer: whether `GraphQLNodeLoader` returns the user (it exists and the
/// viewer passes its read checks); otherwise the node is null.
pub(super) async fn other_user_node(req: &GqlRequest, target: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if !ggdb::user_exists(pool, target).await.map_err(db_err)? {
        return Ok(false);
    }
    let me = req.user_id;
    let shared = canvas_policy::enrollment_facts::node_user_shared_course_ids(pool, me, target)
        .await
        .map_err(db_err)?;
    let scope = GroupScope { users: vec![UserId(me), UserId(target)], courses: shared.clone(), ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| Policy::new(&facts, f, now).node_user_visible(UserId(me), UserId(target), &shared))
        .await
        .map_err(db_err)
}

/// `{"data":{"legacyNode":null}}`.
fn null_user_node(req: &GqlRequest) -> Outcome {
    Ok(req.call.json(json!({ "data": { "legacyNode": null } })))
}

// ============================================================================
// 1. GetRecentGrades
// ============================================================================

async fn handle_get_recent_grades(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid, "User").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    // `return [] unless object == current_user`
    if target_uid != req.user_id {
        if !other_user_node(req, target_uid).await? {
            return null_user_node(req);
        }
        return ok_empty_recent_grades(req, target_uid, include_typename);
    }

    let first = var_i64(&req.variables, "first");
    let after = var_str(&req.variables, "after");
    let course_filter = var_str(&req.variables, "courseFilter").filter(|s| !s.is_empty());
    // `observed_user_id.present?`, then `User.find_by(id:)`: none is `[]`.
    let observed_uid = match var_id(&req.variables, "observedUserId") {
        None => None,
        Some(ref s) if s.trim().is_empty() => None,
        Some(s) => match crate::api::find::find_id(&s)? {
            Some(id) => Some(id),
            None => return ok_empty_recent_grades(req, target_uid, include_typename),
        },
    };

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    let (user_for_submissions, mut active_course_ids) = if let Some(obs_id) = observed_uid {
        if !gdb_dash::user_exists(pool, obs_id)
            .await
            .map_err(db_err)?
        {
            return ok_empty_recent_grades(req, target_uid, include_typename);
        }
        let obs_courses: HashSet<i64> =
            gdb_dash::observer_course_ids_for_student(pool, req.user_id, obs_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
        let student_courses = current_course_ids_for_dashboard(req, obs_id, now).await?;
        let inter: Vec<i64> = student_courses
            .into_iter()
            .filter(|cid| obs_courses.contains(cid))
            .collect();
        (obs_id, inter)
    } else {
        (
            req.user_id,
            current_course_ids_for_dashboard(req, req.user_id, now).await?,
        )
    };

    if let Some(cf) = course_filter {
        let cf_id = parse_ruby_to_i(cf);
        active_course_ids.retain(|&cid| cid == cf_id);
    }

    if active_course_ids.is_empty() {
        return ok_empty_recent_grades(req, target_uid, include_typename);
    }

    let start_at = now - TimeDelta::weeks(4);
    let mut rows = gw6::recent_graded_submissions(pool, user_for_submissions, &active_course_ids, start_at, 20)
        .await
        .map_err(db_err)?;
    let commented = gw6::recent_commented_submissions(pool, user_for_submissions, &active_course_ids, start_at, 20)
        .await
        .map_err(db_err)?;
    rows.extend(commented);

    // Match Rails: `sort_by { |t| t.last_comment_at || t.created_at }.reverse.uniq`
    // Note: Ruby `Array#sort_by` + `.reverse` reverses equal elements; sort by key DESC.
    rows.sort_by(|a, b| {
        let ka = a.last_comment_at.unwrap_or(a.created_at);
        let kb = b.last_comment_at.unwrap_or(b.created_at);
        kb.cmp(&ka)
    });
    let mut seen_ids = HashSet::new();
    rows.retain(|r| seen_ids.insert(r.submission_id));

    // Check `discussion_checkpoints` feature flag per account for checkpoint filtering
    let env = flag_env(&req.call).await?;
    let mut acct_checkpoints: HashMap<i64, bool> = HashMap::new();
    for r in &rows {
        if r.has_sub_assignments || r.assignment_kind.as_deref() == Some("SubAssignment") {
            if !acct_checkpoints.contains_key(&r.course_account_id) {
                let target = Target::account(&env, r.course_account_id)
                    .await
                    .map_err(db_err)?;
                let enabled = env
                    .feature_enabled(&target, "discussion_checkpoints")
                    .await
                    .unwrap_or(false);
                acct_checkpoints.insert(r.course_account_id, enabled);
            }
        }
    }
    rows.retain(|r| {
        let cp_enabled = acct_checkpoints.get(&r.course_account_id).copied().unwrap_or(false);
        let drop_parent = r.has_sub_assignments && cp_enabled;
        let drop_sub = r.assignment_kind.as_deref() == Some("SubAssignment") && !cp_enabled;
        !(drop_parent || drop_sub)
    });

    let total_count = rows.len() as i64;
    let slice = paginate_connection(&rows, first, after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let origin = &req.call.origin;

    // For unposted submissions, compute `Submission#user_can_read_grade?` =
    // `assignment.user_can_read_grades?` || !`hide_grade_from_student?`.
    let unposted_cids: Vec<CourseId> = slice
        .edges
        .iter()
        .filter(|(_, r)| r.posted_at.is_none())
        .map(|(_, r)| CourseId(r.course_id))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let (grader_courses, manual_assignments): (HashSet<i64>, HashSet<i64>) = if unposted_cids.is_empty() {
        (HashSet::new(), HashSet::new())
    } else {
        let scope = GroupScope {
            users: vec![UserId(req.user_id)],
            courses: unposted_cids.clone(),
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let mut pflags = PolicyFlags::new(&req.call.ctx.app.flags);
        let graders: HashSet<i64> = pflags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let u = Some(UserId(req.user_id));
                unposted_cids
                    .iter()
                    .filter(|cid| {
                        facts.courses.get(cid).is_some_and(|c| {
                            p.grants(c, u, "view_all_grades") || p.grants(c, u, "manage_grades")
                        })
                    })
                    .map(|cid| cid.0)
                    .collect()
            })
            .await
            .map_err(db_err)?;
        let mut manual = HashSet::new();
        let mut by_course: HashMap<i64, Vec<i64>> = HashMap::new();
        for (_, r) in &slice.edges {
            if r.posted_at.is_none() && !graders.contains(&r.course_id) {
                by_course.entry(r.course_id).or_default().push(r.assignment_id);
            }
        }
        for (cid, aids) in by_course {
            let pps = ggdb::course_post_policies(pool, cid, &aids).await.map_err(db_err)?;
            let mut c_pm = false;
            let mut a_pm: HashMap<i64, bool> = HashMap::new();
            for pp in pps {
                match pp.assignment_id {
                    Some(aid) => {
                        a_pm.insert(aid, pp.post_manually);
                    }
                    None => c_pm = pp.post_manually,
                }
            }
            for aid in aids {
                if a_pm.get(&aid).copied().unwrap_or(c_pm) {
                    manual.insert(aid);
                }
            }
        }
        (graders, manual)
    };

    let mut nodes_json = Vec::with_capacity(slice.edges.len());
    for (_, r) in &slice.edges {
        let can_read_grade = if r.posted_at.is_some() || grader_courses.contains(&r.course_id) {
            true
        } else {
            let post_manually = manual_assignments.contains(&r.assignment_id);
            let hide = if post_manually {
                true
            } else {
                r.workflow_state == "graded"
                    || (r.workflow_state == "submitted" && r.graded_at.is_some())
            };
            !hide
        };
        let url_asgn_id = if r.assignment_kind.as_deref() == Some("SubAssignment") {
            r.parent_assignment_id.unwrap_or(r.assignment_id)
        } else {
            r.assignment_id
        };
        let html_url = format!("{origin}/courses/{}/assignments/{url_asgn_id}", r.course_id);

        let sub_types: Vec<Value> = {
            let raw_parts: Vec<&str> = r
                .submission_types
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .collect();
            VALID_SUBMISSION_TYPES
                .iter()
                .filter(|t| raw_parts.contains(*t))
                .map(|t| Value::String((*t).to_string()))
                .collect()
        };

        let quiz_val = if let Some(qid) = r.quiz_id {
            let mut q = Map::new();
            q.insert("_id".into(), Value::String(qid.to_string()));
            q.insert("title".into(), opt_str(r.quiz_title.clone()));
            add_typename(&mut q, include_typename, "Quiz");
            Value::Object(q)
        } else {
            Value::Null
        };

        let disc_val = if let Some(did) = r.discussion_id {
            let mut d = Map::new();
            d.insert("_id".into(), Value::String(did.to_string()));
            d.insert("title".into(), opt_str(r.discussion_title.clone()));
            add_typename(&mut d, include_typename, "Discussion");
            Value::Object(d)
        } else {
            Value::Null
        };

        let mut course_obj = Map::new();
        course_obj.insert("_id".into(), Value::String(r.course_id.to_string()));
        course_obj.insert("name".into(), opt_str(r.course_name.clone()));
        course_obj.insert("courseCode".into(), opt_str(r.course_code.clone()));
        add_typename(&mut course_obj, include_typename, "Course");

        let mut asgn_obj = Map::new();
        asgn_obj.insert("_id".into(), Value::String(r.assignment_id.to_string()));
        asgn_obj.insert("name".into(), opt_str(r.assignment_name.clone()));
        asgn_obj.insert("htmlUrl".into(), Value::String(html_url));
        asgn_obj.insert("pointsPossible".into(), f64_val(r.points_possible));
        asgn_obj.insert("gradingType".into(), opt_str(r.grading_type.clone()));
        asgn_obj.insert("submissionTypes".into(), Value::Array(sub_types));
        asgn_obj.insert("quiz".into(), quiz_val);
        asgn_obj.insert("discussion".into(), disc_val);
        asgn_obj.insert("course".into(), Value::Object(course_obj));
        add_typename(&mut asgn_obj, include_typename, "Assignment");

        let mut sub_obj = Map::new();
        sub_obj.insert("_id".into(), Value::String(r.submission_id.to_string()));
        sub_obj.insert("score".into(), if can_read_grade { f64_val(r.score) } else { Value::Null });
        sub_obj.insert("grade".into(), if can_read_grade { opt_str(r.grade.clone()) } else { Value::Null });
        sub_obj.insert("excused".into(), Value::Bool(r.excused));
        sub_obj.insert("submittedAt".into(), opt_iso8601(r.submitted_at));
        sub_obj.insert("gradedAt".into(), opt_iso8601(r.graded_at));
        sub_obj.insert("state".into(), Value::String(r.workflow_state.clone()));
        sub_obj.insert("assignment".into(), Value::Object(asgn_obj));
        add_typename(&mut sub_obj, include_typename, "Submission");
        nodes_json.push(Value::Object(sub_obj));
    }

    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(slice.has_next_page));
    page_info.insert("hasPreviousPage".into(), Value::Bool(slice.has_previous_page));
    page_info.insert("endCursor".into(), opt_str(slice.end_cursor));
    page_info.insert("startCursor".into(), opt_str(slice.start_cursor));
    page_info.insert("totalCount".into(), Value::Number(total_count.into()));
    add_typename(&mut page_info, include_typename, "TotalCountPageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes_json));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    add_typename(&mut conn, include_typename, "SubmissionConnection");

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert("courseWorkSubmissionsConnection".into(), Value::Object(conn));
    add_typename(&mut user_obj, include_typename, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

fn ok_empty_recent_grades(req: &GqlRequest, target_uid: i64, include_typename: bool) -> Outcome {
    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(false));
    page_info.insert("hasPreviousPage".into(), Value::Bool(false));
    page_info.insert("endCursor".into(), Value::Null);
    page_info.insert("startCursor".into(), Value::Null);
    page_info.insert("totalCount".into(), Value::Number(0.into()));
    add_typename(&mut page_info, include_typename, "TotalCountPageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(Vec::new()));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    add_typename(&mut conn, include_typename, "SubmissionConnection");

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert("courseWorkSubmissionsConnection".into(), Value::Object(conn));
    add_typename(&mut user_obj, include_typename, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 2. GetUserGroups
// ============================================================================

async fn handle_get_user_groups(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userID") else {
        return required_variable(req, "userID");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid, "User").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    // `groups`: only the current user's
    if target_uid != req.user_id {
        if !other_user_node(req, target_uid).await? {
            return null_user_node(req);
        }
        let mut user_obj = Map::new();
        user_obj.insert("groups".into(), Value::Null);
        add_typename(&mut user_obj, include_typename, "User");
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(user_obj));
        return Ok(req.call.json(data_response(data)));
    }

    let pool = req.call.ctx.app.db.default_pool();
    let groups = gw6::user_current_groups(pool, req.user_id)
        .await
        .map_err(db_err)?;

    let course_ids: Vec<i64> = groups
        .iter()
        .filter(|g| g.context_type.as_deref() == Some("Course"))
        .filter_map(|g| g.context_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let visible_courses: HashSet<i64> = if !course_ids.is_empty() {
        let now = req.call.ctx.clock.now_naive();
        let rows = gdb_dash::dashboard_enrollments_for_user(pool, req.user_id)
            .await
            .map_err(db_err)?;
        let mut ok = HashSet::new();
        for r in &rows {
            if !course_ids.contains(&r.course_id) {
                continue;
            }
            if matches!(
                r.enrollment_workflow_state.as_str(),
                "inactive" | "completed" | "deleted" | "rejected"
            ) {
                continue;
            }
            let based = enrollment_state_based_on_date(
                req,
                r.enrollment_id,
                &r.enrollment_workflow_state,
                r.es_state.as_deref(),
                r.es_restricted_access,
                r.es_state_is_current,
                r.es_access_is_current,
                r.es_state_valid_until,
                now,
            ).await?;
let state = based.effective.as_str();
            if matches!(state, "inactive" | "completed" | "deleted" | "rejected") {
                continue;
            }
            let is_admin_enr = matches!(
                r.enrollment_type.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            );
            if is_admin_enr || r.course_workflow_state == "available" {
                ok.insert(r.course_id);
            }
        }
        ok
    } else {
        HashSet::new()
    };

    let mut group_nodes = Vec::new();
    for g in groups {
        if g.context_type.as_deref() == Some("Course") {
            if !g.context_id.is_some_and(|cid| visible_courses.contains(&cid)) {
                continue;
            }
        }
        let mut gm = Map::new();
        gm.insert("_id".into(), Value::String(g.id.to_string()));
        gm.insert("name".into(), opt_str(g.name));
        add_typename(&mut gm, include_typename, "Group");
        group_nodes.push(Value::Object(gm));
    }

    let mut user_obj = Map::new();
    user_obj.insert("groups".into(), Value::Array(group_nodes));
    add_typename(&mut user_obj, include_typename, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 3. ExternalTools
// ============================================================================

async fn handle_external_tools(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseID") else {
        return required_variable(req, "courseID");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_cid, "Course", "course").await {
        Ok(id) => id,
        Err(out) => return out,
    };

    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };

    let pool = req.call.ctx.app.db.default_pool();
    let chain: Vec<i64> = adb::account_chain(pool, course.account_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let tools = gw6::context_external_tools_for_course_and_accounts(
        pool,
        course.id,
        &chain,
        "homework_submission",
    )
    .await
    .map_err(db_err)?;

    let mut nodes = Vec::with_capacity(tools.len());
    for t in tools {
        let icon_url = extract_tool_icon_url(t.settings.as_deref());
        let mut settings_obj = Map::new();
        settings_obj.insert("iconUrl".into(), opt_str(icon_url));
        add_typename(&mut settings_obj, include_typename, "ExternalToolSettings");

        let mut tm = Map::new();
        tm.insert("_id".into(), Value::String(t.id.to_string()));
        tm.insert("description".into(), opt_str(t.description));
        tm.insert("name".into(), Value::String(t.name));
        tm.insert("settings".into(), Value::Object(settings_obj));
        add_typename(&mut tm, include_typename, "ExternalTool");
        nodes.push(Value::Object(tm));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    add_typename(&mut conn, include_typename, "ExternalToolConnection");

    let mut course_obj = Map::new();
    course_obj.insert("externalToolsConnection".into(), Value::Object(conn));
    add_typename(&mut course_obj, include_typename, "Course");

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(course_obj));
    Ok(req.call.json(data_response(data)))
}

fn extract_tool_icon_url(settings: Option<&str>) -> Option<String> {
    if let Some(s) = settings {
        if let Ok(v) = yaml::decode(s) {
            if let Some(u) = v.get("icon_url").and_then(YVal::as_str) {
                if !u.is_empty() {
                    return Some(u.to_string());
                }
            }
        }
    }
    None
}

// ============================================================================
// 4. GetUserEnrollments
// ============================================================================

async fn handle_get_user_enrollments(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid, "User").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let mut rows = gw6::user_current_enrollments_ordered(pool, target_uid)
        .await
        .map_err(db_err)?;
    // another user: a visible node, then only the enrollments the viewer
    // can `:read`
    if target_uid != req.user_id {
        if !other_user_node(req, target_uid).await? {
            return null_user_node(req);
        }
        let me = UserId(req.user_id);
        let courses: Vec<CourseId> =
            rows.iter().map(|r| CourseId(r.course_id)).collect::<HashSet<_>>().into_iter().collect();
        let scope = GroupScope { users: vec![me, UserId(target_uid)], courses, ..Default::default() };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        let readable: HashSet<i64> = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                rows.iter()
                    .filter(|r| {
                        facts.group_facts.enrollments.get(&r.enrollment_id).is_some_and(|e| p.grants(e, Some(me), "read"))
                    })
                    .map(|r| r.enrollment_id)
                    .collect()
            })
            .await
            .map_err(db_err)?;
        rows.retain(|r| readable.contains(&r.enrollment_id));
    }

    let mut enrs = Vec::with_capacity(rows.len());
    for r in rows {
        let term_val = if let Some(tid) = r.term_id {
            let mut tm = Map::new();
            tm.insert("_id".into(), Value::String(tid.to_string()));
            tm.insert("name".into(), opt_str(r.term_name));
            add_typename(&mut tm, include_typename, "Term");
            Value::Object(tm)
        } else {
            Value::Null
        };

        let mut cm = Map::new();
        cm.insert("_id".into(), Value::String(r.course_id.to_string()));
        cm.insert("name".into(), opt_str(r.course_name));
        cm.insert("term".into(), term_val);
        add_typename(&mut cm, include_typename, "Course");

        let mut em = Map::new();
        em.insert("course".into(), Value::Object(cm));
        em.insert("type".into(), Value::String(r.enrollment_type));
        add_typename(&mut em, include_typename, "Enrollment");
        enrs.push(Value::Object(em));
    }

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert("enrollments".into(), Value::Array(enrs));
    add_typename(&mut user_obj, include_typename, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. GetUserConversations
// ============================================================================

async fn handle_get_user_conversations(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid, "User").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    // `conversations_connection`: only the current user's
    if target_uid != req.user_id {
        if !other_user_node(req, target_uid).await? {
            return null_user_node(req);
        }
        let mut user_obj = Map::new();
        user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
        user_obj.insert("conversationsConnection".into(), Value::Null);
        add_typename(&mut user_obj, include_typename, "User");
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(user_obj));
        return Ok(req.call.json(data_response(data)));
    }

    let first = var_i64(&req.variables, "first");
    let scope_str = var_str(&req.variables, "scope").unwrap_or("");
    let scope = match scope_str {
        "unread" => ConversationScope::Unread,
        "starred" => ConversationScope::Starred,
        "sent" => ConversationScope::Sent,
        "archived" => ConversationScope::Archived,
        _ => ConversationScope::Inbox,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let mut cps = inbox_store::list_conversation_participants(
        pool,
        req.user_id,
        scope,
        &[],
        FilterMode::And,
        false,
        None,
    )
    .await
    .map_err(db_err)?;

    if !cps.is_empty() {
        let horizon_courses = gio::horizon_student_course_ids(pool, req.user_id)
            .await
            .map_err(db_err)?;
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

    let page = paginate_connection(&cps, first, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_conv_ids: Vec<i64> = page.edges.iter().map(|(_, cp)| cp.conversation_id).collect();

    let convs = inbox_store::find_conversations(pool, &page_conv_ids)
        .await
        .map_err(db_err)?;
    let conv_map: HashMap<i64, ConversationRow> = convs.into_iter().map(|c| (c.id, c)).collect();

    let all_parts = gio::conversation_participants_by_conversation_ids(pool, &page_conv_ids)
        .await
        .map_err(db_err)?;
    let mut parts_by_conv: HashMap<i64, Vec<gio::ConversationParticipantBriefRow>> = HashMap::new();
    for p in all_parts {
        parts_by_conv.entry(p.conversation_id).or_default().push(p);
    }

    let latest_msgs = gio::latest_visible_message_per_conversation(pool, req.user_id, &page_conv_ids)
        .await
        .map_err(db_err)?;
    let latest_msg_map: HashMap<i64, gio::VisibleConversationMessageRow> = latest_msgs
        .into_iter()
        .map(|m| (m.conversation_id, m))
        .collect();

    let mut needed_user_ids: Vec<i64> = Vec::new();
    for parts in parts_by_conv.values() {
        for p in parts {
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
        .map_err(db_err)?;
    let user_map: HashMap<i64, UserBrief> = users.into_iter().map(|u| (u.id, u)).collect();

    let mut avatar_cache: HashMap<i64, Option<String>> = HashMap::new();
    for u in user_map.values() {
        let av = avatar_url_for_user_opt(
            req,
            Some(u.id),
            u.avatar_image_url.as_deref(),
            u.avatar_image_source.as_deref(),
            u.avatar_state.as_deref(),
            true,
        )
        .await?;
        avatar_cache.insert(u.id, av);
    }

    let mut nodes: Vec<Value> = Vec::with_capacity(page.edges.len());
    for (_, cp) in &page.edges {
        let conv_val = if let Some(conv) = conv_map.get(&cp.conversation_id) {
            let conv_parts = parts_by_conv
                .get(&conv.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut part_nodes = Vec::with_capacity(conv_parts.len());
            for p in conv_parts {
                let user_v = match user_map.get(&p.user_id) {
                    Some(u) => {
                        let mut um = Map::new();
                        um.insert("_id".into(), Value::String(u.id.to_string()));
                        um.insert("name".into(), opt_str(u.name.clone()));
                        um.insert(
                            "avatarUrl".into(),
                            opt_str(avatar_cache.get(&u.id).cloned().flatten()),
                        );
                        add_typename(&mut um, include_typename, "User");
                        Value::Object(um)
                    }
                    None => Value::Null,
                };
                let mut pm = Map::new();
                pm.insert("user".into(), user_v);
                add_typename(&mut pm, include_typename, "ConversationParticipant");
                part_nodes.push(Value::Object(pm));
            }
            let mut parts_conn = Map::new();
            parts_conn.insert("nodes".into(), Value::Array(part_nodes));
            add_typename(&mut parts_conn, include_typename, "ConversationParticipantConnection");

            let mut msg_nodes = Vec::new();
            if let Some(m) = latest_msg_map.get(&conv.id) {
                let author_v = match m.author_id.and_then(|aid| user_map.get(&aid)) {
                    Some(u) => {
                        let mut am = Map::new();
                        am.insert("_id".into(), Value::String(u.id.to_string()));
                        am.insert("name".into(), opt_str(u.name.clone()));
                        am.insert(
                            "avatarUrl".into(),
                            opt_str(avatar_cache.get(&u.id).cloned().flatten()),
                        );
                        add_typename(&mut am, include_typename, "User");
                        Value::Object(am)
                    }
                    None => Value::Null,
                };
                let mut mm = Map::new();
                mm.insert("_id".into(), Value::String(m.id.to_string()));
                mm.insert("body".into(), Value::String(m.body.clone().unwrap_or_default()));
                mm.insert("createdAt".into(), opt_iso8601(m.created_at));
                mm.insert("author".into(), author_v);
                add_typename(&mut mm, include_typename, "ConversationMessage");
                msg_nodes.push(Value::Object(mm));
            }
            let mut msgs_conn = Map::new();
            msgs_conn.insert("nodes".into(), Value::Array(msg_nodes));
            add_typename(&mut msgs_conn, include_typename, "ConversationMessageConnection");

            let mut cm = Map::new();
            cm.insert("_id".into(), Value::String(conv.id.to_string()));
            cm.insert("subject".into(), opt_str(conv.subject.clone()));
            cm.insert("updatedAt".into(), opt_iso8601(conv.updated_at));
            cm.insert("conversationMessagesConnection".into(), Value::Object(msgs_conn));
            cm.insert("conversationParticipantsConnection".into(), Value::Object(parts_conn));
            add_typename(&mut cm, include_typename, "Conversation");
            Value::Object(cm)
        } else {
            Value::Null
        };

        let mut cp_obj = Map::new();
        cp_obj.insert("conversation".into(), conv_val);
        cp_obj.insert("workflowState".into(), Value::String(cp.workflow_state.clone()));
        add_typename(&mut cp_obj, include_typename, "ConversationParticipant");
        nodes.push(Value::Object(cp_obj));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    add_typename(&mut conn, include_typename, "ConversationParticipantConnection");

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert("conversationsConnection".into(), Value::Object(conn));
    add_typename(&mut user_obj, include_typename, "User");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. ObserversForStudents
// ============================================================================

async fn handle_observers_for_students(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_cid, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };

    let student_ids: Option<Vec<i64>> = match req.variables.get("studentIds") {
        // `[ID!]`, already coerced
        Some(v) if !v.is_null() => {
            let arr = super::helpers::list_items(Some(v));
            let mut ids = Vec::with_capacity(arr.len());
            for v in arr {
                let s = super::helpers::id_text(v);
                match super::helpers::prepare_relay_or_legacy_id(&s, "User") {
                    // `where(associated_user_id:)` casts each id
                    super::helpers::Prepared::Id(t) => ids.push(crate::api::find::where_id(&t).unwrap_or(crate::api::find::NO_ROW)),
                    super::helpers::Prepared::WrongType => return Err(super::helpers::prepared_list_error()),
                    super::helpers::Prepared::InvalidInput => {
                        // the prepare runs before the connection's own checks
                        let err = super::helpers::invalid_input_error(&req.raw_query, &["course", "enrollmentsConnection"], &s);
                        let mut course_obj = Map::new();
                        course_obj.insert("enrollmentsConnection".into(), Value::Null);
                        add_typename(&mut course_obj, include_typename, "Course");
                        return Ok(req.call.json(json!({ "errors": [err], "data": { "course": Value::Object(course_obj) } })));
                    }
                }
            }
            // `filter[:associated_user_ids].present?`: an empty list filters nothing
            (!ids.is_empty()).then_some(ids)
        }
        _ => None,
    };

    let can_list = course_has_any_right(
        req,
        &facts,
        course.id,
        &["read_roster", "view_all_grades", "manage_grades"],
    )
    .await?;

    if !can_list {
        let mut course_obj = Map::new();
        course_obj.insert("enrollmentsConnection".into(), Value::Null);
        add_typename(&mut course_obj, include_typename, "Course");
        let mut data = Map::new();
        data.insert("course".into(), Value::Object(course_obj));
        return Ok(req.call.json(data_response(data)));
    }

    // `apply_enrollment_visibility`: a section-limited viewer sees their sections
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let sections = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .and_then(|c| p.enrollment_visibility_sections(c, UserId(req.user_id)))
        })
        .await
        .map_err(db_err)?;

    let rows = gw6::active_observers_for_students(pool, course.id, student_ids.as_deref(), sections.as_deref())
        .await
        .map_err(db_err)?;

    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(&rows, Some(100), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);

    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, r) in &page.edges {
        let mut u_obj = Map::new();
        u_obj.insert("_id".into(), Value::String(r.observer_user_id.to_string()));
        u_obj.insert("name".into(), opt_str(r.observer_name.clone()));
        u_obj.insert("sortableName".into(), opt_str(r.observer_sortable_name.clone()));
        add_typename(&mut u_obj, include_typename, "User");

        let mut assoc_obj = Map::new();
        assoc_obj.insert("_id".into(), Value::String(r.associated_user_id.to_string()));
        add_typename(&mut assoc_obj, include_typename, "User");

        let mut e_obj = Map::new();
        e_obj.insert("_id".into(), Value::String(r.enrollment_id.to_string()));
        e_obj.insert("type".into(), Value::String(r.enrollment_type.clone()));
        e_obj.insert("user".into(), Value::Object(u_obj));
        e_obj.insert("associatedUser".into(), Value::Object(assoc_obj));
        add_typename(&mut e_obj, include_typename, "Enrollment");
        nodes.push(Value::Object(e_obj));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("endCursor".into(), opt_str(page.end_cursor));
    add_typename(&mut pi, include_typename, "TotalCountPageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    add_typename(&mut conn, include_typename, "EnrollmentConnection");

    let mut course_obj = Map::new();
    course_obj.insert("enrollmentsConnection".into(), Value::Object(conn));
    add_typename(&mut course_obj, include_typename, "Course");

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(course_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 7. UpsertCustomGradingStatusMutation
// ============================================================================

fn valid_hex_color(color: &str) -> bool {
    let bytes = color.as_bytes();
    if !(bytes.len() == 4 || bytes.len() == 7) || bytes[0] != b'#' {
        return false;
    }
    bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

async fn handle_upsert_custom_grading_status(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(color) = req.variables.get("color").and_then(Value::as_str) else {
        return required_variable(req, "color");
    };
    let Some(name) = req.variables.get("name").and_then(Value::as_str) else {
        return required_variable(req, "name");
    };
    // `input[:id] ? custom_grade_statuses.active.find(input[:id]) : new` (no
    // prepare): any given id, `""` too, is a `find`
    let existing_id: Option<i64> = match var_id(&req.variables, "id") {
        None => None,
        Some(s) => Some(crate::api::find::find_id(&s)?.unwrap_or(crate::api::find::NO_ROW)),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let flag_on = if let Some(sa_id) = env.site_admin_id {
        let site_admin_target = Target::account(&env, sa_id)
            .await
            .map_err(db_err)?;
        env.feature_enabled(&site_admin_target, "custom_gradebook_statuses")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    if !flag_on {
        return graphql_exec_error(
            req,
            "upsertCustomGradeStatus",
            "custom gradebook statuses feature flag is disabled",
        );
    }

    let root_account_id = req.call.ctx.domain_root_account.id;
    // the `find` raises before the permission check
    if let Some(id) = existing_id
        && !gw6::active_custom_grade_statuses_for_root(pool, root_account_id)
            .await
            .map_err(db_err)?
            .iter()
            .any(|s| s.id == id)
    {
        return graphql_exec_error(req, "upsertCustomGradeStatus", "custom grade status not found");
    }
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        accounts: vec![AccountId(root_account_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_manage = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .accounts
                .get(&AccountId(root_account_id))
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "manage"))
        })
        .await
        .map_err(db_err)?;
    if !can_manage {
        return graphql_exec_error(req, "upsertCustomGradeStatus", "Insufficient permissions");
    }

    let active_statuses = gw6::active_custom_grade_statuses_for_root(pool, root_account_id)
        .await
        .map_err(db_err)?;

    let existing_opt = if let Some(id) = existing_id {
        match active_statuses.iter().find(|s| s.id == id) {
            Some(e) => Some(e),
            None => {
                return graphql_exec_error(req, "upsertCustomGradeStatus", "custom grade status not found");
            }
        }
    } else {
        None
    };

    // ActiveModel validations for `CustomGradeStatus` in declaration order
    let mut val_errs: Vec<(Option<&str>, String)> = Vec::new();
    if color.trim().is_empty() {
        val_errs.push((Some("color"), "can't be blank".into()));
    }
    if color.chars().count() > 7 {
        val_errs.push((Some("color"), "is too long (maximum is 7 characters)".into()));
    }
    if !valid_hex_color(color) {
        val_errs.push((Some("color"), "is invalid".into()));
    }
    if name.trim().is_empty() {
        val_errs.push((Some("name"), "can't be blank".into()));
    }
    if name.chars().count() > 14 {
        val_errs.push((Some("name"), "is too long (maximum is 14 characters)".into()));
    }
    if let Some(ex) = existing_opt {
        let icon = ex.icon.as_deref().unwrap_or("");
        if !icon.trim().is_empty() {
            if icon.chars().count() > 10 {
                val_errs.push((None, "is too long (maximum is 10 characters)".into()));
            }
            if !matches!(icon, "custom-1" | "custom-2" | "custom-3") {
                val_errs.push((None, "is not included in the list".into()));
            }
        }
        if icon.trim().is_empty() {
            val_errs.push((None, "can't be blank".into()));
        }
        if active_statuses.len() > 3 {
            val_errs.push((
                None,
                format!("Custom grade status limit reached for root account with id {root_account_id}, only 3 custom grade statuses are allowed"),
            ));
        }
        if !icon.trim().is_empty()
            && active_statuses
                .iter()
                .any(|s| s.id != ex.id && s.icon.as_deref() == Some(icon))
        {
            val_errs.push((None, "is already in use by another active status".into()));
        }
    } else if active_statuses.len() > 2 {
        val_errs.push((
            None,
            format!("Custom grade status limit reached for root account with id {root_account_id}, only 3 custom grade statuses are allowed"),
        ));
    }
    if !val_errs.is_empty() {
        let errs_json: Vec<Value> = val_errs
            .into_iter()
            .map(|(attr, msg)| {
                let mut e = Map::new();
                e.insert("attribute".into(), attr.map(|a| Value::String(a.into())).unwrap_or(Value::Null));
                e.insert("message".into(), Value::String(msg));
                add_typename(&mut e, include_typename, "ValidationError");
                Value::Object(e)
            })
            .collect();
        let mut payload = Map::new();
        payload.insert("customGradeStatus".into(), Value::Null);
        payload.insert("errors".into(), Value::Array(errs_json));
        add_typename(&mut payload, include_typename, "UpsertCustomGradeStatusPayload");
        let mut data = Map::new();
        data.insert("upsertCustomGradeStatus".into(), Value::Object(payload));
        return Ok(req.call.json(data_response(data)));
    }

    let row = if let Some(ex) = existing_opt {
        gw6::update_custom_grade_status(pool, ex.id, name, color, now)
            .await
            .map_err(crate::api::Fallback::after_write)?
    } else {
        // write-safety-reset: the write is in the other branch
        let used: HashSet<&str> = active_statuses
            .iter()
            .filter_map(|s| s.icon.as_deref())
            .collect();
        let icon: Option<&str> = ["custom-1", "custom-2", "custom-3"]
            .iter()
            .copied()
            .find(|ic| !used.contains(*ic));
        gw6::insert_custom_grade_status_opt(pool, root_account_id, req.user_id, name, color, icon, now)
            .await
            .map_err(crate::api::Fallback::after_write)?
    };

    let mut status_obj = Map::new();
    status_obj.insert("id".into(), Value::String(row.id.to_string()));
    status_obj.insert("name".into(), Value::String(row.name));
    status_obj.insert("color".into(), Value::String(row.color));
    status_obj.insert("icon".into(), opt_str(row.icon));
    add_typename(&mut status_obj, include_typename, "CustomGradeStatus");

    let mut payload = Map::new();
    payload.insert("customGradeStatus".into(), Value::Object(status_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "UpsertCustomGradeStatusPayload");

    let mut data = Map::new();
    data.insert("upsertCustomGradeStatus".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 8. DeleteCustomGradingStatusMutation
// ============================================================================

async fn handle_delete_custom_grading_status(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    // `CustomGradeStatus.active.find(input[:id])` (no prepare)
    let id = crate::api::find::find_id(&raw_id)?.unwrap_or(crate::api::find::NO_ROW);

    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let flag_on = if let Some(sa_id) = env.site_admin_id {
        let site_admin_target = Target::account(&env, sa_id)
            .await
            .map_err(db_err)?;
        env.feature_enabled(&site_admin_target, "custom_gradebook_statuses")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    if !flag_on {
        return graphql_exec_error(
            req,
            "deleteCustomGradeStatus",
            "custom gradebook statuses feature flag is disabled",
        );
    }

    let Some(status) = gw6::find_active_custom_grade_status(pool, id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "deleteCustomGradeStatus", "custom grade status not found");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        accounts: vec![AccountId(status.root_account_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_manage = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .accounts
                .get(&AccountId(status.root_account_id))
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "manage"))
        })
        .await
        .map_err(db_err)?;
    if !can_manage {
        return graphql_exec_error(req, "deleteCustomGradeStatus", "Insufficient permissions");
    }

    gw6::soft_delete_custom_grade_status(pool, status.id, req.user_id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let mut payload = Map::new();
    payload.insert("customGradeStatusId".into(), Value::String(status.id.to_string()));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "DeleteCustomGradeStatusPayload");

    let mut data = Map::new();
    data.insert("deleteCustomGradeStatus".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 9-11. SpeedGraderLegacy_{Create,Update,Delete}CommentBankItem
// ============================================================================

/// `CommentBankItem`'s only validation, `length: { maximum:
/// maximum_text_length, allow_blank: false }` (1 to 65535 characters):
/// `errors_for(record)` instead of a save.
async fn comment_length_error(
    req: &GqlRequest,
    comment: &str,
    field: &str,
    payload_type: &str,
    include_typename: bool,
) -> Result<Option<axum::response::Response>, Fallback> {
    // `length: { maximum:, allow_blank: false }`: an implied minimum of 1
    const MAX: i64 = 65535;
    let len = comment.chars().count() as i64;
    if (1..=MAX).contains(&len) {
        return Ok(None);
    }
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let message = if len == 0 {
        crate::i18n::t_count(
            &locale,
            "errors.messages.too_short",
            "is too short (minimum is 1 character)",
            "is too short (minimum is %{count} characters)",
            1,
            &[],
        )
    } else {
        crate::i18n::t_count(
            &locale,
            "errors.messages.too_long",
            "is too long (maximum is 1 character)",
            "is too long (maximum is %{count} characters)",
            MAX,
            &[],
        )
    };
    let mut err = Map::new();
    err.insert("attribute".into(), json!("comment"));
    err.insert("message".into(), json!(message));
    add_typename(&mut err, include_typename, "ValidationError");
    let mut payload = Map::new();
    payload.insert("commentBankItem".into(), Value::Null);
    payload.insert("errors".into(), json!([Value::Object(err)]));
    add_typename(&mut payload, include_typename, payload_type);
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(payload));
    Ok(Some(req.call.json(data_response(data))))
}

async fn handle_create_comment_bank_item(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let Some(comment) = req.variables.get("comment").and_then(Value::as_str) else {
        return required_variable(req, "comment");
    };
    // `Course.active.find_by(id: <prepared>)`
    let course_id = match prepared_root_id(req, &raw_cid, "Course", "createCommentBankItem") {
        Err(out) => return out,
        Ok(t) => t.and_then(|t| crate::api::find::where_id(&t)).unwrap_or(crate::api::find::NO_ROW),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "createCommentBankItem", "Course not found");
    };
    if course.workflow_state == "deleted" {
        return graphql_exec_error(req, "createCommentBankItem", "Course not found");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    if !course_has_any_right(req, &facts, course.id, &["manage_grades"]).await? {
        return graphql_exec_error(req, "createCommentBankItem", "not found");
    }
    if let Some(res) = comment_length_error(req, comment, "createCommentBankItem", "CreateCommentBankItemPayload", include_typename).await? {
        return Ok(res);
    }

    let now = req.call.ctx.clock.now_naive();
    let row = gw6::insert_comment_bank_item(
        pool,
        course.id,
        course.root_account_id,
        req.user_id,
        comment,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    let mut item_obj = Map::new();
    item_obj.insert("id".into(), Value::String(row.id.to_string()));
    item_obj.insert("comment".into(), Value::String(row.comment));
    add_typename(&mut item_obj, include_typename, "CommentBankItem");

    let mut payload = Map::new();
    payload.insert("commentBankItem".into(), Value::Object(item_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "CreateCommentBankItemPayload");

    let mut data = Map::new();
    data.insert("createCommentBankItem".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn handle_update_comment_bank_item(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    let Some(comment) = req.variables.get("comment").and_then(Value::as_str) else {
        return required_variable(req, "comment");
    };
    // `CommentBankItem.active.find(<prepared>)`
    let id = match prepared_root_id(req, &raw_id, "CommentBankItem", "updateCommentBankItem") {
        Err(out) => return out,
        Ok(Some(t)) => crate::api::find::find_id(&t)?.unwrap_or(crate::api::find::NO_ROW),
        Ok(None) => crate::api::find::NO_ROW,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(existing) = gw6::find_active_comment_bank_item(pool, id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "updateCommentBankItem", "Record not found");
    };
    if existing.user_id != req.user_id {
        return graphql_exec_error(req, "updateCommentBankItem", "not found");
    }
    if let Some(res) = comment_length_error(req, comment, "updateCommentBankItem", "UpdateCommentBankItemPayload", include_typename).await? {
        return Ok(res);
    }

    let now = req.call.ctx.clock.now_naive();
    let row = gw6::update_comment_bank_item(pool, existing.id, comment, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let mut item_obj = Map::new();
    item_obj.insert("id".into(), Value::String(row.id.to_string()));
    item_obj.insert("comment".into(), Value::String(row.comment));
    add_typename(&mut item_obj, include_typename, "CommentBankItem");

    let mut payload = Map::new();
    payload.insert("commentBankItem".into(), Value::Object(item_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "UpdateCommentBankItemPayload");

    let mut data = Map::new();
    data.insert("updateCommentBankItem".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn handle_delete_comment_bank_item(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    // `CommentBankItem.active.find_by(id: <prepared>)`
    let id = match prepared_root_id(req, &raw_id, "CommentBankItem", "deleteCommentBankItem") {
        Err(out) => return out,
        Ok(t) => t.and_then(|t| crate::api::find::where_id(&t)).unwrap_or(crate::api::find::NO_ROW),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(existing) = gw6::find_active_comment_bank_item(pool, id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "deleteCommentBankItem", "Unable to find CommentBankItem");
    };
    if existing.user_id != req.user_id {
        return graphql_exec_error(req, "deleteCommentBankItem", "not found");
    }

    let now = req.call.ctx.clock.now_naive();
    gw6::soft_delete_comment_bank_item(pool, existing.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let mut payload = Map::new();
    payload.insert("commentBankItemId".into(), Value::String(existing.id.to_string()));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "DeleteCommentBankItemPayload");

    let mut data = Map::new();
    data.insert("deleteCommentBankItem".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 12. SetAssignmentPostPolicy
// ============================================================================

async fn handle_set_assignment_post_policy(req: &GqlRequest, include_typename: bool, with_id: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return required_variable(req, "assignmentId");
    };
    let Some(post_manually) = var_bool(&req.variables, "postManually") else {
        return required_variable(req, "postManually");
    };
    // `String#blank?`
    let post_comments_at = var_str(&req.variables, "postCommentsAt").filter(|s| !s.trim().is_empty());
    let post_grades_at = var_str(&req.variables, "postGradesAt").filter(|s| !s.trim().is_empty());
    let post_params_blank = post_comments_at.is_none() && post_grades_at.is_none();

    let assignment_id = match prepared_find_id(req, &raw_aid, "Assignment", "setAssignmentPostPolicy") {
        Ok(id) => id,
        Err(out) => return out,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = gw6::find_assignment_for_post_policy(pool, assignment_id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(
            req,
            "setAssignmentPostPolicy",
            "An assignment with that id does not exist",
        );
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    if !course_has_any_right(req, &facts, asgn.context_id, &["manage_grades"]).await? {
        return graphql_exec_error(req, "setAssignmentPostPolicy", "not found");
    }

    if !post_manually {
        if asgn.anonymous_grading {
            return graphql_exec_error(
                req,
                "setAssignmentPostPolicy",
                "Anonymous assignments must be manually posted",
            );
        }
        if asgn.moderated_grading && asgn.grades_published_at.is_none() {
            return graphql_exec_error(
                req,
                "setAssignmentPostPolicy",
                "Moderated assignments must be manually posted until grades are released",
            );
        }
    }

    let now = req.call.ctx.clock.now_naive();
    let sched_on = if post_manually {
        let env = flag_env(&req.call).await?;
        if let Some(sa_id) = env.site_admin_id {
            let site_admin_target = Target::account(&env, sa_id)
                .await
                .map_err(db_err)?;
            env.feature_enabled(&site_admin_target, "scheduled_feedback_releases")
                .await
                .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };
    // Parse scheduled release timestamps (ActiveRecord casts unparseable strings to nil).
    let parse_dt = |raw: Option<&str>| -> Option<NaiveDateTime> {
        let s = raw?.trim();
        if s.is_empty() {
            return None;
        }
        chrono::DateTime::parse_from_rfc3339(s)
            .map(|t| t.naive_utc())
            .ok()
            .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
            .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok())
    };
    let parsed_sched: Option<(NaiveDateTime, NaiveDateTime)> =
        if sched_on && !post_params_blank {
            let pc_opt = parse_dt(post_comments_at.as_deref());
            let pg_opt = parse_dt(post_grades_at.as_deref());
            let mut sp_errs: Vec<Value> = Vec::new();
            if pc_opt.is_none() {
                sp_errs.push(json!({"field": "post_comments_at", "message": "can't be blank", "error_code": "blank"}));
            }
            if pg_opt.is_none() {
                sp_errs.push(json!({"field": "post_grades_at", "message": "can't be blank", "error_code": "blank"}));
            }
            if let (Some(pc), Some(pg)) = (pc_opt, pg_opt) {
                if pg < pc {
                    sp_errs.push(json!({
                        "field": "post_grades_at",
                        "message": "must be the same as or after post_comments_at",
                        "error_code": "must be the same as or after post_comments_at",
                    }));
                }
            }
            // In Rails, `ScheduledPost#save!` raises `RecordInvalid` inside
            // `GraphqlPostgresTimeout`'s transaction, rolling back `post_policies`.
            // Validate before mutating `post_policies`.
            if !sp_errs.is_empty() {
                return Ok(req.call.enc.render(
                    axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "errors": sp_errs }),
                ));
            }
            Some((pc_opt.unwrap(), pg_opt.unwrap()))
        } else {
            None
        };

    let prior_manual = gw6::assignment_post_policy_manual(pool, asgn.context_id, asgn.id)
        .await
        .map_err(db_err)?;
    let (pp_id, saved_pm) = gw6::upsert_assignment_post_policy(
        pool,
        asgn.context_id,
        asgn.id,
        asgn.root_account_id,
        post_manually,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    let existing = gw6::scheduled_post_for_policy(pool, pp_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    // after_update :remove_scheduled_post when post_manually turns false.
    if !post_manually && prior_manual == Some(true) {
        if let Some(sp) = &existing {
            gw6::delete_scheduled_post(pool, sp.id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }
    if sched_on {
        if let Some((pc, pg)) = parsed_sched {
            let cutoff = now + chrono::Duration::minutes(30);
            let enqueue_id = match &existing {
                None => {
                    gw6::insert_scheduled_post(pool, asgn.id, pp_id, asgn.root_account_id, pc, pg, now)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                    if pc <= cutoff || pg <= cutoff {
                        gw6::scheduled_post_for_policy(pool, pp_id)
                            .await
                            .map_err(crate::api::Fallback::after_write)?
                            .map(|sp| sp.id)
                    } else {
                        None
                    }
                }
                Some(sp) => {
                    let c_changed = sp.post_comments_at != pc;
                    let g_changed = sp.post_grades_at != pg;
                    if c_changed || g_changed {
                        gw6::update_scheduled_post(pool, sp.id, pc, pg, now)
                            .await
                            .map_err(crate::api::Fallback::after_write)?;
                        if (c_changed && pc <= cutoff) || (g_changed && pg <= cutoff) {
                            Some(sp.id)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            };
            if let Some(sp_id) = enqueue_id {
                let default_shard = canvas_db::default_shard_id(pool)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_class("ScheduledPost", "process_scheduled_posts")
                        .kwargs(vec![("ids".into(), RubyValue::Array(vec![RubyValue::Int(sp_id)]))])
                        .sender(canvas_jobs::ruby::Sender::Other),
                );
                let opts = RubyOptions {
                    shard_id: shard_id_from_default(default_shard),
                    ..RubyOptions::default()
                };
                let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
                enqueue_ruby_job(&mut conn, &job, &opts, now)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
            }
        } else if let Some(sp) = &existing {
            gw6::delete_scheduled_post(pool, sp.id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }

    let mut pp_obj = Map::new();
    if with_id {
        pp_obj.insert("_id".into(), Value::String(pp_id.to_string()));
    }
    pp_obj.insert("postManually".into(), Value::Bool(saved_pm));
    add_typename(&mut pp_obj, include_typename, "PostPolicy");

    let mut payload = Map::new();
    payload.insert("postPolicy".into(), Value::Object(pp_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "SetAssignmentPostPolicyPayload");

    let mut data = Map::new();
    data.insert("setAssignmentPostPolicy".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 13. UpdateRubricArchivedState
// ============================================================================

async fn handle_update_rubric_archived_state(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    let Some(archived) = var_bool(&req.variables, "archived") else {
        return required_variable(req, "archived");
    };
    // `Rubric.find(input[:id])` (no prepare)
    let rubric_id = crate::api::find::find_id(&raw_id)?.unwrap_or(crate::api::find::NO_ROW);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(rubric) = gw6::find_rubric_for_archive(pool, rubric_id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "updateRubricArchivedState", &format!("Rubric not found: {raw_id}"));
    };

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_manage, enhanced_enabled) = match rubric.context_type.as_str() {
        "Course" => {
            let scope = GroupScope {
                users: vec![UserId(req.user_id)],
                courses: vec![CourseId(rubric.context_id)],
                ..Default::default()
            };
            let facts = load_groups(pool, &scope)
                .await
                .map_err(db_err)?;
            let can = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    facts
                        .courses
                        .get(&CourseId(rubric.context_id))
                        .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "manage_rubrics"))
                })
                .await
                .map_err(db_err)?;
            let course_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Course(rubric.context_id)).await.map_err(db_err)?;
            let enh = env
                .feature_enabled(&course_target, "enhanced_rubrics")
                .await
                .unwrap_or(false);
            (can, enh)
        }
        "Account" => {
            let scope = GroupScope {
                users: vec![UserId(req.user_id)],
                accounts: vec![AccountId(rubric.context_id)],
                ..Default::default()
            };
            let facts = load_groups(pool, &scope)
                .await
                .map_err(db_err)?;
            let can = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    facts
                        .accounts
                        .get(&AccountId(rubric.context_id))
                        .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "manage_rubrics"))
                })
                .await
                .map_err(db_err)?;
            let acct_target = Target::account(&env, rubric.context_id)
                .await
                .map_err(db_err)?;
            let enh = env
                .feature_enabled(&acct_target, "enhanced_rubrics")
                .await
                .unwrap_or(false);
            (can, enh)
        }
        _ => (false, false),
    };

    if !can_manage {
        return graphql_exec_error(req, "updateRubricArchivedState", "not found");
    }

    let final_state = if !enhanced_enabled {
        rubric.workflow_state
    } else if archived {
        if rubric.workflow_state != "active" {
            rubric.workflow_state
        } else {
            let updated = gw6::update_rubric_workflow_state(pool, rubric.id, "archived", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            updated.workflow_state
        }
    } else {
        // write-safety-reset: the write is in the other branch
        if rubric.workflow_state != "archived" {
            rubric.workflow_state
        } else {
            let updated = gw6::update_rubric_workflow_state(pool, rubric.id, "active", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            updated.workflow_state
        }
    };

    let mut r_obj = Map::new();
    r_obj.insert("_id".into(), Value::String(rubric.id.to_string()));
    r_obj.insert("workflowState".into(), Value::String(final_state));
    add_typename(&mut r_obj, include_typename, "Rubric");

    let mut payload = Map::new();
    payload.insert("rubric".into(), Value::Object(r_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "UpdateRubricArchivedStatePayload");

    let mut data = Map::new();
    data.insert("updateRubricArchivedState".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 14. UpdateLearnerDashboardTabSelection
// ============================================================================

async fn handle_update_learner_dashboard_tab_selection(
    req: &GqlRequest,
    include_typename: bool,
) -> Outcome {
    let Some(tab) = req.variables.get("tab").and_then(Value::as_str) else {
        return required_variable(req, "tab");
    };
    // a `LearnerDashboardTabType` (dashboard or courses), already coerced

    let pool = req.call.ctx.app.db.default_pool();
    let user_row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;

    let mut prefs_pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(user_row.preferences.as_deref())?;

    // User#set_preference: the value goes to user_preference_values and the
    // preferences hash keeps an :external marker (saved only when it changes)
    let key = "learner_dashboard_tab_selection";
    ddb::upsert_pref_value(pool, req.user_id, key, None, &yaml::encode(&YVal::Str(tab.to_string())))
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if !matches!(get_pref_raw_entry(&prefs_pairs, key), Some(YVal::Symbol(s)) if s == "external") {
        set_yaml_pref_key(&mut prefs_pairs, key, YVal::Symbol("external".into()));
        let dumped = yaml::encode(&YVal::Hash(prefs_pairs));
        let now = req.call.ctx.clock.now_naive();
        ddb::update_user_preferences(pool, req.user_id, &dumped, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    let mut payload = Map::new();
    payload.insert("tab".into(), Value::String(tab.to_string()));
    payload.insert("errors".into(), Value::Null);
    add_typename(
        &mut payload,
        include_typename,
        "UpdateLearnerDashboardTabSelectionPayload",
    );

    let mut data = Map::new();
    data.insert("updateLearnerDashboardTabSelection".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 15. UpdateWidgetDashboardLayout
// ============================================================================

const VALID_WIDGET_TYPES: &[&str] = &[
    "course_work_summary",
    "course_work",
    "course_work_combined",
    "course_grades",
    "announcements",
    "people",
    "todo_list",
    "progress_overview",
    "recent_grades",
    "inbox",
    "educator_announcement_creation",
    "educator_todo_list",
    "educator_content_quality",
];

fn validate_widget_layout_errors(layout: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    let Some(obj) = layout.as_object() else {
        errs.push("Layout configuration must be an object".into());
        return errs;
    };
    if !obj.contains_key("columns") {
        errs.push("Layout configuration must include 'columns' field".into());
        return errs;
    }
    if !obj.contains_key("widgets") {
        errs.push("Layout configuration must include 'widgets' field".into());
        return errs;
    }
    let columns = match obj.get("columns").and_then(Value::as_i64) {
        Some(c) if c > 0 => c,
        Some(_) => {
            errs.push("'columns' must be a positive integer".into());
            return errs;
        }
        None => {
            errs.push("'columns' must be an integer".into());
            return errs;
        }
    };
    let Some(widgets) = obj.get("widgets").and_then(Value::as_array) else {
        errs.push("'widgets' must be an array".into());
        return errs;
    };
    for (index, w) in widgets.iter().enumerate() {
        let Some(wm) = w.as_object() else {
            errs.push(format!("Widget at index {index} must be an object"));
            continue;
        };
        for field in ["id", "type", "position", "title"] {
            let present = wm.get(field).is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
            if !present {
                errs.push(format!("Widget at index {index} must have '{field}' field"));
            }
        }
        if let Some(wt) = wm.get("type").filter(|v| !v.is_null() && !matches!(v, Value::Bool(false))) {
            let wtype = wt.as_str().unwrap_or("");
            if !VALID_WIDGET_TYPES.contains(&wtype) {
                let display = match wt {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                errs.push(format!("Widget at index {index} has invalid type '{display}'."));
            }
        }
        if let Some(pos_val) = wm.get("position").filter(|v| !v.is_null() && !matches!(v, Value::Bool(false))) {
            let Some(pos) = pos_val.as_object() else {
                errs.push(format!("Position for widget at index {index} must be an object"));
                continue;
            };
            for field in ["col", "row", "relative"] {
                let Some(v) = pos.get(field) else {
                    errs.push(format!("Position for widget at index {index} must have '{field}' field"));
                    continue;
                };
                match v.as_i64() {
                    None => errs.push(format!("Position '{field}' for widget at index {index} must be an integer")),
                    Some(n) if n <= 0 => errs.push(format!("Position '{field}' for widget at index {index} must be a positive integer")),
                    Some(_) => {}
                }
            }
        }
    }
    if !errs.is_empty() {
        return errs;
    }
    for (index, w) in widgets.iter().enumerate() {
        if let Some(col) = w.as_object().and_then(|m| m.get("position")).and_then(Value::as_object).and_then(|p| p.get("col")).and_then(Value::as_i64) {
            if col > columns {
                errs.push(format!("Widget at index {index} has column {col} which exceeds configured columns {columns}"));
            }
        }
    }
    if !errs.is_empty() {
        return errs;
    }
    let mut seen_pos: HashSet<(i64, i64)> = HashSet::new();
    for w in widgets {
        if let Some(pos) = w.as_object().and_then(|m| m.get("position")).and_then(Value::as_object) {
            if let (Some(col), Some(row)) = (pos.get("col").and_then(Value::as_i64), pos.get("row").and_then(Value::as_i64)) {
                if !seen_pos.insert((col, row)) {
                    errs.push(format!("Multiple widgets at position (col: {col}, row: {row})"));
                }
            }
        }
    }
    errs
}

fn yaml_ruby_class(v: &YVal) -> &'static str {
    match v {
        YVal::Nil => "nil",
        YVal::Bool(true) => "true",
        YVal::Bool(false) => "false",
        YVal::Int(_) | YVal::BigInt(_) => "an instance of Integer",
        YVal::Float(_) => "an instance of Float",
        YVal::BigDecimal(_) => "an instance of BigDecimal",
        YVal::Str(_) | YVal::Binary(_) => "an instance of String",
        YVal::Symbol(_) => "an instance of Symbol",
        YVal::Array(_) => "an instance of Array",
        YVal::Hash(_) | YVal::HashWithIndifferentAccess(_) => "an instance of Hash",
        _ => "an instance of Object",
    }
}

async fn handle_update_widget_dashboard_layout(
    req: &GqlRequest,
    include_typename: bool,
) -> Outcome {
    let Some(layout_str) = req.variables.get("layout").and_then(Value::as_str) else {
        return required_variable(req, "layout");
    };
    let val_err = |msg: String| {
        let mut e = Map::new();
        e.insert("message".into(), Value::String(msg));
        add_typename(&mut e, include_typename, "ValidationError");
        let mut payload = Map::new();
        payload.insert("layout".into(), Value::Null);
        payload.insert("errors".into(), Value::Array(vec![Value::Object(e)]));
        add_typename(&mut payload, include_typename, "UpdateWidgetDashboardLayoutPayload");
        let mut data = Map::new();
        data.insert("updateWidgetDashboardLayout".into(), Value::Object(payload));
        Ok(req.call.json(data_response(data)))
    };

    let layout_val: Option<Value> = if layout_str.trim().is_empty() {
        None
    } else {
        let parsed: Value = match serde_json::from_str(layout_str) {
            Ok(v) => v,
            Err(_) => {
                let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
                return val_err(crate::i18n::t_inferred(&locale, "Invalid JSON format for widget dashboard layout", &[]));
            }
        };
        match parsed {
            Value::String(ref s) if s.is_empty() => None,
            Value::Null => None,
            other => {
                let errs = validate_widget_layout_errors(&other);
                if !errs.is_empty() {
                    return val_err(errs.join(", "));
                }
                Some(other)
            }
        }
    };

    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let root_target = Target::account(&env, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?;
    let is_educator = env
        .feature_enabled(&root_target, "educator_dashboard")
        .await
        .unwrap_or(false)
        && gdb_dash::is_educator_dashboard_user(pool, req.user_id)
            .await
            .map_err(db_err)?;
    let pref_key = if is_educator {
        "educator_dashboard_config"
    } else {
        "widget_dashboard_config"
    };

    let user_row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;

    let mut prefs_pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(user_row.preferences.as_deref())?;

    let existing_val = get_pref_from_pairs(pool, req.user_id, &prefs_pairs, pref_key).await?;
    let mut config_pairs: Vec<(YVal, YVal)> = match existing_val {
        None | Some(YVal::Nil) | Some(YVal::Bool(false)) => Vec::new(),
        Some(YVal::Hash(h)) | Some(YVal::HashWithIndifferentAccess(h)) => h,
        Some(YVal::Array(_)) => {
            return Err(Fallback::after_write(RubyError {
                class: "TypeError",
                message: "no implicit conversion of String into Integer".into(),
            }));
        }
        Some(other) => {
            return Err(Fallback::after_write(RubyError {
                class: "NoMethodError",
                message: format!("undefined method '[]=' for {}", yaml_ruby_class(&other)),
            }));
        }
    };

    let layout_yaml = match &layout_val {
        Some(v) => json_to_yaml(v)?,
        None => YVal::Nil,
    };
    set_yaml_str_key(&mut config_pairs, "layout", layout_yaml);

    let now = req.call.ctx.clock.now_naive();
    let encoded = yaml::encode(&YVal::Hash(config_pairs));
    ddb::upsert_pref_value(pool, req.user_id, pref_key, None, &encoded)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let already_ext = matches!(
        get_pref_raw_entry(&prefs_pairs, pref_key),
        Some(YVal::Symbol(s)) if s == "external"
    );
    if !already_ext {
        set_yaml_pref_key(&mut prefs_pairs, pref_key, YVal::Symbol("external".into()));
        let dumped = yaml::encode(&YVal::Hash(prefs_pairs));
        ddb::update_user_preferences(pool, req.user_id, &dumped, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    let out_layout = match &layout_val {
        Some(v) => Value::String(serde_json::to_string(v).unwrap_or_default()),
        None => Value::Null,
    };
    let mut payload = Map::new();
    payload.insert("layout".into(), out_layout);
    payload.insert("errors".into(), Value::Null);
    add_typename(
        &mut payload,
        include_typename,
        "UpdateWidgetDashboardLayoutPayload",
    );

    let mut data = Map::new();
    data.insert("updateWidgetDashboardLayout".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 16. UpdateAnnouncementReadState
// ============================================================================

pub(super) async fn handle_update_announcement_read_state(
    req: &GqlRequest,
    include_typename: bool,
) -> Outcome {
    let Some(raw_tid) = var_id(&req.variables, "discussionTopicId") else {
        return required_variable(req, "discussionTopicId");
    };
    let Some(read) = var_bool(&req.variables, "read") else {
        return required_variable(req, "read");
    };
    let topic_id = match prepared_find_id(req, &raw_tid, "DiscussionTopic", "updateDiscussionReadState") {
        Ok(id) => id,
        Err(out) => return out,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gw6::find_discussion_topic_for_read_state(pool, topic_id)
        .await
        .map_err(db_err)?
    else {
        return root_field_error(req, "updateDiscussionReadState", "not found");
    };

    let scope = match topic.context_type.as_str() {
        "Course" => GroupScope {
            users: vec![UserId(req.user_id)],
            courses: vec![CourseId(topic.context_id)],
            ..Default::default()
        },
        "Group" => {
            let group = gdb::find_group(pool, topic.context_id)
                .await
                .map_err(db_err)?;
            let courses = group
                .as_ref()
                .filter(|g| g.context_type.as_deref() == Some("Course"))
                .and_then(|g| g.context_id)
                .map(|cid| vec![CourseId(cid)])
                .unwrap_or_default();
            GroupScope {
                users: vec![UserId(req.user_id)],
                courses,
                groups: vec![topic.context_id],
                ..Default::default()
            }
        }
        _ => return root_field_error(req, "updateDiscussionReadState", "not found"),
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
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
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return root_field_error(req, "updateDiscussionReadState", "not found");
    }

    // `change_all_read_state` gets `:read`, a Symbol, so `update_stream_item_state`'s
    // `new_state == "read"` is false and no module action runs.
    let new_state = if read { "read" } else { "unread" };
    let root_account_id = topic
        .root_account_id
        .unwrap_or(req.call.ctx.domain_root_account.id);

    dstore::update_stream_item_read_state(pool, "DiscussionTopic", topic.id, req.user_id, new_state)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    dstore::bulk_mark_topic_entries_read_state(
        pool,
        topic.id,
        req.user_id,
        root_account_id,
        new_state,
        Some(false),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    // The mutation passes `:unread`, a Symbol, so `update_participants_read_state`'s
    // `new_state == "unread"` is false and the count is 0 either way.
    let unread_count = 0;
    let upsert = TopicParticipantUpsert {
        topic_id: topic.id,
        user_id: req.user_id,
        root_account_id,
        default_unread_count: unread_count,
        default_subscribed: false,
        summary_enabled: false,
        new_state: Some(new_state),
        offset: 0,
        new_count: Some(unread_count),
        subscribed: None,
        now,
    };
    dstore::upsert_topic_participant(pool, &upsert)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let mut dt_obj = Map::new();
    dt_obj.insert("_id".into(), Value::String(topic.id.to_string()));
    add_typename(&mut dt_obj, include_typename, "Discussion");

    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(dt_obj));
    add_typename(&mut payload, include_typename, "UpdateDiscussionReadStatePayload");

    let mut data = Map::new();
    data.insert("updateDiscussionReadState".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 17 & 18. AcceptEnrollmentInvitation / RejectEnrollmentInvitation
// ============================================================================

async fn handle_accept_enrollment_invitation(
    req: &GqlRequest,
    include_typename: bool,
) -> Outcome {
    let Some(uuid) = var_str(&req.variables, "enrollmentUuid") else {
        return required_variable(req, "enrollmentUuid");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(enr) = gw6::find_enrollment_by_uuid(pool, uuid)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(
            req,
            "acceptEnrollmentInvitation",
            "Enrollment invitation not found",
        );
    };
    if enr.user_id != req.user_id {
        return graphql_exec_error(req, "acceptEnrollmentInvitation", "Unauthorized");
    }
    if enr.workflow_state != "invited" {
        return graphql_exec_error(
            req,
            "acceptEnrollmentInvitation",
            "Enrollment is not in invited state",
        );
    }

    // `enrollment.accept!`: `invited?` goes by date, and the save recalculates
    // the enrollment state row
    let now = req.call.ctx.clock.now_naive();
    if !crate::routes::enrollments::api::accept_invited_enrollment(pool, enr.course_id, enr.id, now).await? {
        // write-safety: `false` is the not-invited answer, before any write
        return graphql_exec_error(
            req,
            "acceptEnrollmentInvitation",
            "Enrollment is not in invited state",
        );
    }
    // `accept`: a StudentEnrollment then runs `Enrollment.recompute_final_score_in_singleton`
    // (inline outside production)
    if enr.enrollment_type == "StudentEnrollment" {
        canvas_db::grade_calculator::recompute_final_score(pool, &[enr.user_id], enr.course_id, now, Default::default())
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut c_obj = Map::new();
    c_obj.insert("id".into(), Value::String(encode_relay_id("Course", enr.course_id)));
    c_obj.insert("name".into(), opt_str(enr.course_name));
    add_typename(&mut c_obj, include_typename, "Course");

    let mut e_obj = Map::new();
    e_obj.insert("id".into(), Value::String(encode_relay_id("Enrollment", enr.id)));
    e_obj.insert("course".into(), Value::Object(c_obj));
    add_typename(&mut e_obj, include_typename, "Enrollment");

    let mut payload = Map::new();
    payload.insert("success".into(), Value::Bool(true));
    payload.insert("enrollment".into(), Value::Object(e_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "AcceptEnrollmentInvitationPayload");

    let mut data = Map::new();
    data.insert("acceptEnrollmentInvitation".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

async fn handle_reject_enrollment_invitation(
    req: &GqlRequest,
    include_typename: bool,
) -> Outcome {
    let Some(uuid) = var_str(&req.variables, "enrollmentUuid") else {
        return required_variable(req, "enrollmentUuid");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(enr) = gw6::find_enrollment_by_uuid(pool, uuid)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(
            req,
            "rejectEnrollmentInvitation",
            "Enrollment invitation not found",
        );
    };
    if enr.user_id != req.user_id {
        return graphql_exec_error(req, "rejectEnrollmentInvitation", "Unauthorized");
    }
    if enr.workflow_state != "invited" {
        return graphql_exec_error(
            req,
            "rejectEnrollmentInvitation",
            "Enrollment is not in invited state",
        );
    }

    // `enrollment.reject`: the save recalculates the enrollment state row
    let now = req.call.ctx.clock.now_naive();
    if !crate::routes::enrollments::api::reject_invited_enrollment(pool, enr.course_id, enr.id, now).await? {
        // write-safety: `false` is the not-invited answer, before any write
        return graphql_exec_error(
            req,
            "rejectEnrollmentInvitation",
            "Enrollment is not in invited state",
        );
    }

    let mut e_obj = Map::new();
    e_obj.insert("id".into(), Value::String(encode_relay_id("Enrollment", enr.id)));
    add_typename(&mut e_obj, include_typename, "Enrollment");

    let mut payload = Map::new();
    payload.insert("success".into(), Value::Bool(true));
    payload.insert("enrollment".into(), Value::Object(e_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "RejectEnrollmentInvitationPayload");

    let mut data = Map::new();
    data.insert("rejectEnrollmentInvitation".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 20. SetOverrideStatusMutation
// ============================================================================

async fn handle_set_override_status(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_eid) = var_id(&req.variables, "enrollmentId") else {
        return required_variable(req, "enrollmentId");
    };
    // no prepares: `Score.find_by!(enrollment_id:, grading_period_id:,
    // course_score: grading_period_id.blank?)` casts each id as `where`
    // does (an id no row has when the cast finds none), and
    // `custom_grade_statuses.active.find(id)` unless the id is blank
    use crate::api::find::{NO_ROW, find_id, where_id};
    let enrollment_id = where_id(&raw_eid).unwrap_or(NO_ROW);
    let grading_period_id: Option<i64> = match var_id(&req.variables, "gradingPeriodId") {
        None => None,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => Some(where_id(&s).unwrap_or(NO_ROW)),
    };
    let custom_status_id: Option<i64> = match var_id(&req.variables, "customGradeStatusId") {
        None => None,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => Some(find_id(&s)?.unwrap_or(NO_ROW)),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let flag_on = if let Some(sa_id) = env.site_admin_id {
        let site_admin_target = Target::account(&env, sa_id)
            .await
            .map_err(db_err)?;
        env.feature_enabled(&site_admin_target, "custom_gradebook_statuses")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    if !flag_on {
        return graphql_exec_error(
            req,
            "setOverrideStatus",
            "custom gradebook statuses feature flag is disabled",
        );
    }

    let root_account_id = req.call.ctx.domain_root_account.id;
    let Some(score) =
        gw6::find_score_for_override(pool, enrollment_id, grading_period_id, Some(root_account_id))
            .await
            .map_err(db_err)?
    else {
        return graphql_exec_error(req, "setOverrideStatus", "Score not found");
    };

    let Some(enr) = gw6::find_enrollment_any_for_override(pool, enrollment_id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "setOverrideStatus", "Enrollment not found");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(enr.course_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    if !course_has_any_right(req, &facts, enr.course_id, &["manage_grades"]).await? {
        return graphql_exec_error(req, "setOverrideStatus", "Insufficient permissions");
    }

    if let Some(cgs_id) = custom_status_id {
        if gw6::find_active_custom_grade_status_in_root(pool, cgs_id, root_account_id)
            .await
            .map_err(db_err)?
            .is_none()
        {
            return graphql_exec_error(req, "setOverrideStatus", "CustomGradeStatus not found");
        }
    }

    let now = req.call.ctx.clock.now_naive();
    gw6::update_score_custom_grade_status(pool, score.id, custom_status_id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let mut payload = Map::new();
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "SetOverrideStatusPayload");

    let mut data = Map::new();
    data.insert("setOverrideStatus".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 21. CreateStudentSubmissionComment
// ============================================================================

/// The UI documents for `createSubmissionComment`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CommentDoc {
    /// `CreateStudentSubmissionComment` (`id`/`submissionAttempt` variables).
    Student,
    /// `CreateInboxSubmissionComment` (`submissionId`/`body` variables, inbox payload fragment).
    Inbox,
    /// `CreateSpeedGraderSubmissionComment` (`attempt`, `draftComment`); the
    /// caller cuts the payload to the document.
    SpeedGrader,
}

pub(super) async fn handle_create_student_submission_comment(
    req: &GqlRequest,
    include_typename: bool,
    doc: CommentDoc,
) -> Outcome {
    let inbox = doc == CommentDoc::Inbox;
    let sg = doc == CommentDoc::SpeedGrader;
    let Some(raw_sid) = var_id(&req.variables, if inbox || sg { "submissionId" } else { "id" }) else {
        return required_variable(req, if inbox || sg { "submissionId" } else { "id" });
    };
    let sub_id = match prepared_find_id(req, &raw_sid, "Submission", "createSubmissionComment") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(raw_comment) = req.variables.get(if inbox { "body" } else { "comment" }).and_then(Value::as_str) else {
        return required_variable(req, if inbox { "body" } else { "comment" });
    };
    let mut comment = raw_comment.trim().to_string();

    // `fileIds`: `relay_or_legacy_ids_prepare_func("Attachment")`
    let mut file_ids: Vec<i64> = Vec::new();
    let mut file_id_missing = false;
    if let Some(val) = req.variables.get("fileIds") {
        if !val.is_null() {
            for item in super::helpers::list_items(Some(val)) {
                let raw = super::helpers::id_text(item);
                match super::helpers::prepare_relay_or_legacy_id(&raw, "Attachment") {
                    super::helpers::Prepared::Id(t) => match crate::api::find::where_id(&t) {
                        Some(id) => {
                            if !file_ids.contains(&id) {
                                file_ids.push(id);
                            }
                        }
                        None => file_id_missing = true,
                    },
                    super::helpers::Prepared::WrongType => return Err(super::helpers::prepared_list_error()),
                    super::helpers::Prepared::InvalidInput => {
                        let body = super::helpers::field_invalid_input(&req.raw_query, "createSubmissionComment", &raw);
                        return Ok(req.call.json(body));
                    }
                }
            }
        }
    }
    let media_object_id = var_id(&req.variables, "mediaObjectId").filter(|s| !s.is_empty());
    let media_object_type = var_str(&req.variables, "mediaObjectType").filter(|s| !s.is_empty());
    let reviewer_sub_id = match var_id(&req.variables, "reviewerSubmissionId").filter(|s| !s.is_empty()) {
        Some(raw_rev) => match prepared_find_id(req, &raw_rev, "Submission", "createSubmissionComment") {
            Ok(id) => Some(id),
            Err(out) => return out,
        },
        None => None,
    };

    let mut attempt = var_i64(&req.variables, if sg { "attempt" } else { "submissionAttempt" }).map(|a| a as i32);
    let draft = sg && var_bool(&req.variables, "draftComment").unwrap_or(false);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = gw6::find_submission_for_create_comment(pool, sub_id)
        .await
        .map_err(db_err)?
    else {
        return graphql_exec_error(req, "createSubmissionComment", "not found");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![sub.submission_id],
        assignments: vec![sub.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_comment, can_manage_grades, can_read_as_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let cc = facts
                .coursework
                .submissions
                .get(&sub.submission_id)
                .is_some_and(|s| p.grants(s, u, "comment"));
            let mg = facts
                .courses
                .get(&CourseId(sub.course_id))
                .is_some_and(|c| p.grants(c, u, "manage_grades"));
            let ra = facts
                .courses
                .get(&CourseId(sub.course_id))
                .is_some_and(|c| p.grants(c, u, "read_as_admin"));
            (cc, mg, ra)
        })
        .await
        .map_err(db_err)?;

    if !can_comment {
        return graphql_exec_error(req, "createSubmissionComment", "not found");
    }

    if let Some(ref mid) = media_object_id {
        if !gw6::media_object_exists_by_media_id(pool, mid).await.map_err(db_err)? {
            return graphql_exec_error(req, "createSubmissionComment", "not found");
        }
    }

    let attachments = if file_id_missing {
        return graphql_exec_error(req, "createSubmissionComment", "not found");
    } else if !file_ids.is_empty() {
        let rows = gw6::find_attachments_for_comment(pool, &file_ids).await.map_err(db_err)?;
        if rows.len() != file_ids.len() {
            return graphql_exec_error(req, "createSubmissionComment", "not found");
        }
        for a in &rows {
            // `Attachment` policy `:attach_to_submission_comment`: `context_type == "Assignment" && user == owner`
            if a.context_type != "Assignment" || a.user_id != Some(req.user_id) {
                return graphql_exec_error(req, "createSubmissionComment", "not found");
            }
        }
        // Keep input order
        let mut ordered = Vec::with_capacity(file_ids.len());
        for fid in &file_ids {
            if let Some(a) = rows.iter().find(|r| r.id == *fid) {
                ordered.push(a.clone());
            }
        }
        ordered
    } else {
        Vec::new()
    };

    if comment.is_empty() && media_object_id.is_none() && !attachments.is_empty() {
        let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
        comment = crate::i18n::t(&locale, "attached_files_comment", "Please see attached files.", &[]);
    }
    let html_comment = if comment.is_empty() {
        String::new()
    } else {
        crate::user_content::sanitize(&comment)?
    };

    let mut pr_submission: Option<(i64, gw12::PeerReviewServiceFacts)> = None;
    let peer_ar = if let Some(rev_id) = reviewer_sub_id {
        if !gw6::submission_exists(pool, rev_id)
            .await
            .map_err(db_err)?
        {
            return graphql_exec_error(req, "createSubmissionComment", "not found");
        }
        let Some(ar) = gw6::find_peer_review_assessment_request(pool, rev_id, sub.submission_id)
            .await
            .map_err(db_err)?
        else {
            return graphql_exec_error(req, "createSubmissionComment", "not found");
        };
        if ar.workflow_state == "assigned" && !ar.has_active_rubric_association {
            if let Some(pr_sub_id) = ar.peer_review_sub_assignment_id {
                let pr_subs = ggdb::assignment_user_submissions_brief(pool, pr_sub_id, req.user_id)
                    .await
                    .map_err(db_err)?;
                let already_submitted = pr_subs.iter().any(|s| s.submitted_at.is_some());
                if !already_submitted {
                    if let Some(facts) = gw12::peer_review_service_facts(
                        pool,
                        sub.assignment_id,
                        pr_sub_id,
                        ar.assessor_id.unwrap_or(req.user_id),
                    )
                    .await
                    .map_err(db_err)?
                    {
                        if !facts.parent_has_rubric {
                            pr_submission = Some((pr_sub_id, facts));
                        }
                    }
                }
            }
        }
        Some(ar)
    } else {
        None
    };

    if inbox {
        // `input[:attempt] || latest_attempt`
        if super::ops_reads::flag_on_course(req, sub.course_id, "assignments_2_student").await? {
            attempt = sub.attempt;
        }
        // The payload node's fallbacks, before anything is written.
        super::ops_reads::inbox_comment_node(req, sub.submission_id, None).await?;
    }
    if sg && attempt.is_none() && super::ops_reads::flag_on_course(req, sub.course_id, "assignments_2_student").await? {
        attempt = sub.attempt;
    }
    if comment.is_empty() && media_object_id.is_none() {
        // `assignment.add_submission_comment` returns `[]`, then `nil.mark_read!` raises `NoMethodError`.
        return Err(Fallback::after_write(RubyError {
            class: "NoMethodError",
            message: "undefined method 'mark_read!' for nil".into(),
        }));
    }
    if attempt.is_some_and(|a| a > sub.attempt.unwrap_or(0).max(1)) {
        // `Submission#add_comment` touches the submission before validating the comment.
        gw6::touch_submission(pool, sub.submission_id, now)
            .await
            .map_err(db_err)?;
        let mut e = Map::new();
        e.insert("attribute".into(), Value::String("attempt".into()));
        e.insert(
            "message".into(),
            Value::String("attempt must not be larger than number of submission attempts".into()),
        );
        add_typename(&mut e, include_typename, "ValidationError");
        let mut payload = Map::new();
        payload.insert("submissionComment".into(), Value::Null);
        payload.insert("errors".into(), Value::Array(vec![Value::Object(e)]));
        add_typename(&mut payload, include_typename, "CreateSubmissionCommentPayload");
        let mut data = Map::new();
        if sg {
            data.insert("__typename".into(), Value::String("Mutation".into()));
            data.insert("createSubmissionComment".into(), Value::Object(payload));
            return super::ops_w31_assignments::answer(req, Value::Object(data), None);
        }
        data.insert("createSubmissionComment".into(), Value::Object(payload));
        return Ok(req.call.json(data_response(data)));
    }

    // `save_comment_to_submission` + `Submission#add_comment` (`hide_grade_from_student?` & `comment_causes_posting?`)
    let (comment_hidden, should_post_sub) = if (can_manage_grades || can_read_as_admin) && sub.posted_at.is_none() {
        let pps = ggdb::course_post_policies(pool, sub.course_id, &[sub.assignment_id])
            .await
            .map_err(db_err)?;
        let mut c_pm = false;
        let mut a_pm = None;
        for pp in pps {
            match pp.assignment_id {
                Some(_) => a_pm = Some(pp.post_manually),
                None => c_pm = pp.post_manually,
            }
        }
        let post_manually = a_pm.unwrap_or(c_pm);
        let is_instructor = gw6::is_course_instructor(pool, sub.course_id, req.user_id)
            .await
            .map_err(db_err)?;
        let causes_posting = !draft && !post_manually && (is_instructor || can_read_as_admin);
        if causes_posting {
            (false, true)
        } else {
            let needs_grading = sub.submission_type.is_some()
                && (sub.submission_workflow_state == "pending_review"
                    || ((sub.submission_workflow_state == "submitted" || sub.submission_workflow_state == "graded")
                        && (sub.score.is_none() || sub.grade_matches_current_submission != Some(true))));
            let graded = sub.excused || (sub.score.is_some() && sub.submission_workflow_state == "graded");
            let resubmitted = needs_grading && sub.grade_matches_current_submission == Some(false);
            let hide_grade = if post_manually {
                sub.posted_at.is_none()
            } else {
                (graded || resubmitted) && sub.posted_at.is_none()
            };
            (hide_grade && can_manage_grades, false)
        }
    } else {
        (false, false)
    };

    // Group assignment target submissions (`group_comment?`)
    let group_targets: Option<(String, Vec<(i64, i64)>)> = if let Some(gcid) = sub.group_category_id {
        let group_comment = !sub.grade_group_students_individually
            || var_bool(&req.variables, "groupComment").unwrap_or(false);
        if group_comment {
            if let Some((_gid, members)) =
                gw6::group_member_submissions_for_comment(pool, sub.assignment_id, gcid, sub.user_id)
                    .await
                    .map_err(db_err)?
            {
                if members.len() > 1 {
                    let mut b = [0u8; 16];
                    let _ = getrandom::fill(&mut b);
                    b[6] = (b[6] & 0x0f) | 0x40;
                    b[8] = (b[8] & 0x3f) | 0x80;
                    let uuid = format!(
                        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
                    );
                    Some((uuid, members))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let author = gw6::find_comment_author_brief(pool, req.user_id)
        .await
        .map_err(db_err)?;
    // `SubmissionComment#infer_details`: `author&.short_name || t(:unknown_author, "Someone")`
    let author_name = author
        .as_ref()
        .and_then(|a| a.short_name.as_deref().filter(|s| !s.is_empty()))
        .or_else(|| author.as_ref().and_then(|a| a.name.as_deref().filter(|s| !s.is_empty())))
        .or(Some("Someone"));
    let author_short_name = author
        .as_ref()
        .and_then(|a| a.short_name.clone().filter(|s| !s.is_empty()).or_else(|| a.name.clone()));
    let avatar_url = if let Some(ref a) = author {
        avatar_url_for_user_opt(
            req,
            Some(req.user_id),
            a.avatar_image_url.as_deref(),
            a.avatar_image_source.as_deref(),
            a.avatar_state.as_deref(),
            false,
        )
        .await?
    } else {
        None
    };

    if let Some(ref ar) = peer_ar {
        if ar.workflow_state == "assigned" && !ar.has_active_rubric_association {
            gw6::complete_assessment_request(pool, ar.id, ar.assessor_id, now)
                .await
                .map_err(db_err)?;
        }
    }

    if should_post_sub {
        gw6::post_submission_for_comment(pool, sub.submission_id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        // the posting save's `on_update_send_to_streams`: a grade from the
        // last five minutes goes to the owner's stream
        let posted = canvas_db::submissions_grading::load_submission_by_id(pool, sub.submission_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        // `update!(posted_at:)` runs the save's jobs (touch_graders, update_assignment)
        let unchanged = canvas_db::submission_callbacks::SavedChanges {
            attempt_changed: false,
            body_changed: false,
            suspend_assignment_callbacks: false,
            skip_update_assignment: false,
        };
        canvas_db::submission_callbacks::enqueue_after_save_jobs(pool, &posted, sub.course_id, sub.root_account_id, &unchanged, now)
            .await
            .map_err(Fallback::after_write)?;
        if posted.graded_at.and_then(|g| g.naive()).is_some_and(|g| g > now - chrono::TimeDelta::minutes(5)) {
            canvas_db::submission_callbacks::stream_comment_on_loaded(pool, &posted, &[posted.user_id], now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    let targets: Vec<(i64, i64, Option<&str>)> = match &group_targets {
        Some((uuid, members)) => {
            // Put primary submission first so returned comment matches `add_submission_comment.first`
            let mut v = vec![(sub.submission_id, sub.user_id, Some(uuid.as_str()))];
            for &(msid, muid) in members {
                if msid != sub.submission_id {
                    v.push((msid, muid, Some(uuid.as_str())));
                }
            }
            v
        }
        None => vec![(sub.submission_id, sub.user_id, None)],
    };

    let mut first_comment: Option<(i64, chrono::NaiveDateTime)> = None;
    for (target_sid, target_uid, gcid_uuid) in targets {
        // on_create_send_to_streams serializes the submission instance
        // held by the comment, before the counter cache is refreshed.
        let prior_count = canvas_db::submissions_grading::load_submission_by_id(pool, target_sid)
            .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?.submission_comments_count;
        let (cid, updated_at) = gw6::insert_student_submission_comment_ext(
            pool,
            target_sid,
            sub.course_id,
            sub.root_account_id,
            req.user_id,
            author_name,
            &html_comment,
            attempt,
            comment_hidden,
            sub.anonymous_peer_reviews,
            peer_ar.as_ref().map(|ar| ar.id),
            &file_ids,
            media_object_id.as_deref(),
            media_object_type,
            gcid_uuid,
            draft,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        let mut stream_submission = canvas_db::submissions_grading::load_submission_by_id(pool, target_sid)
            .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
        stream_submission.submission_comments_count = prior_count;
        if first_comment.is_none() {
            first_comment = Some((cid, updated_at));
        }
        if req.user_id != target_uid {
            // `SubmissionComment#update_participation` skips drafts
            if !draft {
            canvas_db::submissions_rows::participate_submission(
                pool,
                target_sid,
                sub.course_id,
                target_uid,
                sub.root_account_id,
                "comment",
                "unread",
                true,
                now,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
            }
            canvas_db::submission_callbacks::stream_comment_on_loaded(pool, &stream_submission, &[target_uid], now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        } else {
            // `SubmissionComment#on_create_send_to_streams`: when student comments,
            // notify `course.instructors_in_charge_of(author_id)` with grading rights.
            let cands = gw6::instructor_candidates_for_student(pool, sub.course_id, req.user_id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            if !cands.is_empty() {
                let iscope = GroupScope {
                    users: cands.iter().copied().map(UserId).collect(),
                    courses: vec![CourseId(sub.course_id)],
                    ..Default::default()
                };
                let ifacts = load_groups(pool, &iscope)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let recipients: Vec<i64> = flags
                    .settle(&env, |f| {
                        let p = Policy::new(&ifacts, f, now);
                        let Some(c) = ifacts.courses.get(&CourseId(sub.course_id)) else {
                            return Vec::new();
                        };
                        cands
                            .iter()
                            .copied()
                            .filter(|&uid| {
                                let u = Some(UserId(uid));
                                p.grants(c, u, "view_all_grades") || p.grants(c, u, "manage_grades")
                            })
                            .collect()
                    })
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                canvas_db::submission_callbacks::stream_comment_on_loaded(
                    pool,
                    &stream_submission,
                    &recipients,
                    now,
                )
                .await
                .map_err(crate::api::Fallback::after_write)?;
            }
        }
    }
    let (cid, updated_at) = first_comment.unwrap();

    if let (Some((pr_sub_id, facts)), Some(ar)) = (&pr_submission, &peer_ar) {
        submit_peer_review(req, sub.assignment_id, sub.course_id, *pr_sub_id, facts, ar.assessor_id.unwrap_or(req.user_id), now)
            .await.map_err(Fallback::after_write)?;
    }

    if inbox {
        let node = super::ops_reads::inbox_comment_node(req, sub.submission_id, Some(cid))
            .await
            .map_err(crate::api::Fallback::after_write)?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut payload = Map::new();
        payload.insert("submissionComment".into(), node);
        payload.insert("errors".into(), Value::Null);
        add_typename(&mut payload, true, "CreateSubmissionCommentPayload");
        let mut data = Map::new();
        data.insert("createSubmissionComment".into(), Value::Object(payload));
        return Ok(req.call.json(data_response(data)));
    }

    let origin = req.call.origin.as_str();
    let disable_verifier = {
        let acct = Target::account(&env, req.call.ctx.domain_root_account.id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        env.feature_enabled(&acct, "disable_adding_uuid_verifier_in_api")
            .await
            .unwrap_or(false)
    };
    let in_app = req
        .call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::Source::Session));
    let att_nodes: Vec<Value> = attachments
        .iter()
        .map(|a| {
            let mut url = format!("{origin}/files/{}/download?download_frd=1", a.id);
            if !disable_verifier && in_app {
                if let Some(v) = a.uuid.as_deref().filter(|s| !s.is_empty()) {
                    url.push_str("&verifier=");
                    url.push_str(v);
                }
            }
            let disp = a
                .display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(a.filename.as_deref())
                .unwrap_or("");
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(a.id.to_string()));
            m.insert("displayName".into(), Value::String(disp.to_string()));
            m.insert("id".into(), Value::String(encode_relay_id("File", a.id)));
            m.insert(
                "mimeClass".into(),
                Value::String(canvas_serializers::attachment::mime_class(a.content_type.as_deref()).to_string()),
            );
            m.insert("url".into(), Value::String(url));
            add_typename(&mut m, include_typename, "File");
            Value::Object(m)
        })
        .collect();

    if sg {
        let comment_text = canvas_a11y::sanitize::html_text(&html_comment);
        // `SubmissionCommentType#author`: hidden from other viewers when moderated
        let author_val = if sub.moderated_grading && req.user_id != sub.user_id {
            Value::Null
        } else {
            json!({
                "__typename": "User",
                "_id": req.user_id.to_string(),
                "id": encode_relay_id("User", req.user_id),
                "name": author.as_ref().and_then(|a| a.name.clone()),
            })
        };
        let node = json!({
            "__typename": "SubmissionComment",
            "_id": cid.to_string(),
            "id": encode_relay_id("SubmissionComment", cid),
            "comment": comment_text,
            "read": true,
            "draft": draft,
            "mediaCommentId": media_object_id,
            "author": author_val,
            "attachments": att_nodes,
        });
        let data = json!({
            "__typename": "Mutation",
            "createSubmissionComment": {
                "__typename": "CreateSubmissionCommentPayload",
                "submissionComment": node,
                "errors": null,
            }
        });
        return super::ops_w31_assignments::answer(req, data, None);
    }

    let mut author_obj = Map::new();
    author_obj.insert("avatarUrl".into(), opt_str(avatar_url));
    author_obj.insert("shortName".into(), opt_str(author_short_name));
    add_typename(&mut author_obj, include_typename, "User");

    let mut c_obj = Map::new();
    c_obj.insert("_id".into(), Value::String(cid.to_string()));
    c_obj.insert("attachments".into(), Value::Array(att_nodes));
    c_obj.insert("author".into(), Value::Object(author_obj));
    c_obj.insert("htmlComment".into(), Value::String(html_comment));
    let media = super::media::one(req, media_object_id.as_ref(), super::media::Fragment::Submission, include_typename)
        .await.map_err(Fallback::after_write)?;
    c_obj.insert("mediaObject".into(), media);
    c_obj.insert("read".into(), Value::Bool(true));
    c_obj.insert("updatedAt".into(), Value::String(iso8601(updated_at)));
    add_typename(&mut c_obj, include_typename, "SubmissionComment");

    let mut payload = Map::new();
    payload.insert("submissionComment".into(), Value::Object(c_obj));
    payload.insert("errors".into(), Value::Null);
    add_typename(&mut payload, include_typename, "CreateSubmissionCommentPayload");

    let mut data = Map::new();
    data.insert("createSubmissionComment".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 22. GetSubmissionDetails
// ============================================================================

async fn handle_get_submission_details(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_sid) = var_id(&req.variables, "submissionId") else {
        return required_variable(req, "submissionId");
    };
    let Some(sub_id) = parse_legacy_id(&raw_sid) else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_comments(pool, sub_id)
        .await
        .map_err(db_err)?
    else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };

    let raw_comments = ggdb::submission_comments_for_submission(pool, sub.submission_id, req.user_id)
        .await
        .map_err(db_err)?;

    let mut scope_users: Vec<UserId> = vec![UserId(req.user_id)];
    for c in &raw_comments {
        if let Some(aid) = c.author_id {
            if !scope_users.contains(&UserId(aid)) {
                scope_users.push(UserId(aid));
            }
        }
    }
    let scope = GroupScope {
        users: scope_users,
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![sub.submission_id],
        assignments: vec![sub.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_sub, can_view_all_grades, can_manage_grades, author_view_all_map) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let sr = facts
                .coursework
                .submissions
                .get(&sub.submission_id)
                .is_some_and(|s| p.grants(s, u, "read"));
            let c_ref = facts.courses.get(&CourseId(sub.course_id));
            let vag = c_ref.is_some_and(|c| p.grants(c, u, "view_all_grades"));
            let mg = c_ref.is_some_and(|c| p.grants(c, u, "manage_grades"));
            let mut amap = HashMap::new();
            if let Some(c) = c_ref {
                for cm in &raw_comments {
                    if let Some(aid) = cm.author_id {
                        amap.entry(aid)
                            .or_insert_with(|| p.grants(c, Some(UserId(aid)), "view_all_grades"));
                    }
                }
            }
            (sr, vag, mg, amap)
        })
        .await
        .map_err(db_err)?;

    if !can_read_sub {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }

    // Rubric assessments (first: 1, filtered to current attempt matching SubmissionInterface#rubric_assessments_connection)
    let ras = ggdb::rubric_assessments_for_submission(pool, sub.submission_id)
        .await
        .map_err(db_err)?;
    let mut ra_nodes: Vec<Value> = Vec::new();
    if let Some(ra) = ras
        .into_iter()
        .find(|r| r.artifact_attempt == sub.submission_attempt)
    {
        let rubric_data = match ra.rubric_id {
            Some(rid) => gw6::find_rubric_data_by_id(pool, rid).await.map_err(db_err)?,
            None => None,
        };
        let criteria = super::ops_grading::parse_rubric_criteria(rubric_data.as_deref()).unwrap_or_default();
        let ratings_val = if ra.data.is_none() {
            Value::Null
        } else {
            let parsed = canvas_db::submissions_rows::parse_rubric_assessment_data(ra.data.as_deref())
                .unwrap_or_default();
            let mut out = Vec::with_capacity(parsed.len());
            for item in parsed {
                let crit_val = match item
                    .criterion_id
                    .as_deref()
                    .and_then(|cid| criteria.iter().find(|c| c.id == cid))
                {
                    Some(c) => {
                        let mut cm = Map::new();
                        cm.insert("_id".into(), Value::String(c.id.clone()));
                        cm.insert("description".into(), opt_str(c.description.clone()));
                        cm.insert("longDescription".into(), opt_str(c.long_description.clone()));
                        cm.insert("points".into(), opt_f64(c.points));
                        add_typename(&mut cm, include_typename, "RubricCriterion");
                        Value::Object(cm)
                    }
                    None => Value::Null,
                };
                let raw_get = |key: &str| -> Option<String> {
                    use canvas_db::serializer_assignment_rows::SimpleVal;
                    item.raw_pairs.iter().find_map(|(k, v)| {
                        if k != key {
                            return None;
                        }
                        match v {
                            SimpleVal::Str(s) => Some(s.clone()),
                            SimpleVal::Int(n) => Some(n.to_string()),
                            SimpleVal::Float(f) => Some(f.to_string()),
                            _ => None,
                        }
                    })
                };
                let rating_id = raw_get("id");
                let description = raw_get("description");
                let comments_html = raw_get("comments_html");
                let mut m = Map::new();
                m.insert("_id".into(), opt_str(rating_id));
                m.insert("criterion".into(), crit_val);
                m.insert("description".into(), opt_str(description));
                m.insert("points".into(), opt_f64(item.points));
                m.insert("comments".into(), opt_str(item.comments));
                m.insert("commentsHtml".into(), opt_str(comments_html));
                add_typename(&mut m, include_typename, "RubricAssessmentRating");
                out.push(Value::Object(m));
            }
            Value::Array(out)
        };
        let mut rm = Map::new();
        rm.insert("_id".into(), Value::String(ra.id.to_string()));
        rm.insert("score".into(), opt_f64(ra.score));
        rm.insert("assessmentRatings".into(), ratings_val);
        add_typename(&mut rm, include_typename, "RubricAssessment");
        ra_nodes.push(Value::Object(rm));
    }

    let is_teacher_grader = can_manage_grades || can_view_all_grades;
    let posted = sub.submission_posted_at.is_some() || sub.submission_posted_comments_at.is_some();
    let post_manually = if !is_teacher_grader && !posted {
        let pps = ggdb::course_post_policies(pool, sub.course_id, &[sub.assignment_id])
            .await
            .map_err(db_err)?;
        let mut c_pm = false;
        let mut a_pm = None;
        for pp in pps {
            match pp.assignment_id {
                Some(_) => a_pm = Some(pp.post_manually),
                None => c_pm = pp.post_manually,
            }
        }
        a_pm.unwrap_or(c_pm)
    } else {
        false
    };

    let mut visible: Vec<&ggdb::SubmissionCommentRow> = Vec::new();
    for c in &raw_comments {
        if c.draft {
            continue;
        }
        if !is_teacher_grader {
            if c.teacher_only_comment {
                continue;
            }
            if c.hidden && c.author_id != Some(req.user_id) {
                continue;
            }
            if post_manually && !posted && c.author_id != Some(req.user_id) {
                continue;
            }
        }
        visible.push(c);
    }

    let total_comments = visible.len() as i64;
    visible.sort_by(|a, b| {
        let ka = (a.created_at.and_utc().timestamp(), a.id);
        let kb = (b.created_at.and_utc().timestamp(), b.id);
        kb.cmp(&ka)
    });

    let anonymize_students = sub.anonymous_grading
        && !ggdb::unposted_anonymous_assignment_ids(pool, &[sub.assignment_id])
            .await
            .map_err(db_err)?
            .is_empty();

    let mut comment_nodes = Vec::new();
    for c in visible.iter().take(5) {
        let can_read_author = match c.author_id {
            None => false,
            Some(aid) => {
                if aid != req.user_id && aid == sub.submission_user_id && anonymize_students {
                    false
                } else {
                    aid == req.user_id
                        || (!c.anonymous && !sub.anonymous_peer_reviews)
                        || can_view_all_grades
                        || author_view_all_map.get(&aid).copied().unwrap_or(false)
                }
            }
        };
        let author_val = if can_read_author {
            if let Some(aid) = c.author_id {
                let mut am = Map::new();
                am.insert("_id".into(), Value::String(aid.to_string()));
                am.insert("name".into(), opt_str(c.author_name.clone()));
                add_typename(&mut am, include_typename, "User");
                Value::Object(am)
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };

        let raw_body = c.comment.as_deref().unwrap_or("");
        let plain_body = canvas_a11y::sanitize::html_text(raw_body);
        let html_body = crate::user_content::sanitize(raw_body)?;
        let mut cm = Map::new();
        cm.insert("_id".into(), Value::String(c.id.to_string()));
        cm.insert("comment".into(), Value::String(plain_body));
        cm.insert("htmlComment".into(), Value::String(html_body));
        cm.insert("author".into(), author_val);
        cm.insert("createdAt".into(), Value::String(iso8601(c.created_at)));
        add_typename(&mut cm, include_typename, "SubmissionComment");
        comment_nodes.push(Value::Object(cm));
    }

    let mut ra_conn = Map::new();
    ra_conn.insert("nodes".into(), Value::Array(ra_nodes));
    add_typename(&mut ra_conn, include_typename, "RubricAssessmentConnection");

    let mut recent_conn = Map::new();
    recent_conn.insert("nodes".into(), Value::Array(comment_nodes));
    add_typename(&mut recent_conn, include_typename, "SubmissionCommentConnection");

    let mut all_pi = Map::new();
    all_pi.insert("totalCount".into(), Value::Number(total_comments.into()));
    add_typename(&mut all_pi, include_typename, "TotalCountPageInfo");

    let mut all_conn = Map::new();
    all_conn.insert("pageInfo".into(), Value::Object(all_pi));
    add_typename(&mut all_conn, include_typename, "SubmissionCommentConnection");

    let mut sub_obj = Map::new();
    sub_obj.insert("_id".into(), Value::String(sub.submission_id.to_string()));
    sub_obj.insert("rubricAssessmentsConnection".into(), Value::Object(ra_conn));
    sub_obj.insert("recentCommentsConnection".into(), Value::Object(recent_conn));
    sub_obj.insert("allCommentsConnection".into(), Value::Object(all_conn));
    add_typename(&mut sub_obj, include_typename, "Submission");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(sub_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// Preference YAML helpers (mirrors ops_dashboard.rs)
// ============================================================================

fn get_pref_raw_entry<'a>(pairs: &'a [(YVal, YVal)], key: &str) -> Option<&'a YVal> {
    pairs
        .iter()
        .find(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
        .map(|(_, v)| v)
}

async fn get_pref_from_pairs(
    pool: &canvas_db::PgPool,
    user_id: i64,
    pairs: &[(YVal, YVal)],
    key: &str,
) -> Result<Option<YVal>, Fallback> {
    match get_pref_raw_entry(pairs, key) {
        None | Some(YVal::Nil) => Ok(None),
        Some(YVal::Symbol(s)) if s == "external" => {
            let Some(row) = ddb::get_pref_value(pool, user_id, key, None)
                .await
                .map_err(db_err)?
            else {
                return Ok(None);
            };
            let Some(raw) = row.value else {
                return Ok(None);
            };
            if raw.trim().is_empty() {
                return Ok(None);
            }
            let parsed =
                crate::api::raised::yaml(&raw)?;
            Ok(Some(parsed))
        }
        Some(other) => Ok(Some(other.clone())),
    }
}

fn set_yaml_pref_key(pairs: &mut Vec<(YVal, YVal)>, key: &str, val: YVal) {
    if let Some(pos) = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
    {
        pairs[pos].1 = val;
    } else {
        pairs.push((YVal::Symbol(key.to_string()), val));
    }
}

fn set_yaml_str_key(pairs: &mut Vec<(YVal, YVal)>, key: &str, val: YVal) {
    if let Some(pos) = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Str(s) if s == key))
    {
        pairs[pos].1 = val;
    } else {
        pairs.push((YVal::Str(key.to_string()), val));
    }
}

fn json_to_yaml(v: &Value) -> Result<YVal, Fallback> {
    match v {
        Value::Null => Ok(YVal::Nil),
        Value::Bool(b) => Ok(YVal::Bool(*b)),
        Value::Number(n) => {
            match n.as_i64() {
                Some(i) => Ok(YVal::Int(i)),
                // serde_json without `arbitrary_precision` has every number as an f64
                None => Ok(YVal::Float(n.as_f64().expect("serde_json number as f64"))),
            }
        }
        Value::String(s) => Ok(YVal::Str(s.clone())),
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_yaml(item)?);
            }
            Ok(YVal::Array(out))
        }
        Value::Object(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (k, v) in map {
                pairs.push((YVal::Str(k.clone()), json_to_yaml(v)?));
            }
            Ok(YVal::Hash(pairs))
        }
    }
}

/// `PeerReview::SubmissionCreatorService#call`: once the assessor has
/// completed the required reviews, submit the peer review sub assignment at
/// the latest of the first comment times of those reviews.
async fn submit_peer_review(
    req: &GqlRequest,
    parent_id: i64,
    course_id: i64,
    pr_sub_id: i64,
    facts: &gw12::PeerReviewServiceFacts,
    assessor_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::submissions_grading as sg;
    if !(facts.parent_active && facts.parent_peer_reviews && facts.pr_active && facts.assessor_active && facts.pr_unsubmitted) {
        return Ok(());
    }
    let pool = req.call.ctx.app.db.default_pool();
    let (count, times) = gw12::completed_review_comment_times(pool, parent_id, assessor_id)
        .await
        .map_err(db_err)?;
    let required = i64::from(facts.peer_review_count);
    if count < required {
        return Ok(());
    }
    let submitted_at = times.iter().take(required.max(0) as usize).max().copied();
    let Some((_, post_manually)) = gw12::assignment_due_and_post_manually(pool, pr_sub_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(());
    };
    let ek = crate::routes::submissions::sub_encryption_key(&req.call)?.to_string();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some("peer_review"),
        body: None,
        url: None,
        attachment_ids: None,
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: facts.pr_due_at.map(Into::into),
        post_manually,
        discussion_checkpoints_enabled: false,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&req.call.ctx, sg::submit_homework(pool, pr_sub_id, assessor_id, &opts, now))
        .await?
        .map_err(|_| Fallback::AFTER_WRITE)?;
    crate::routes::lti::notify_asset_processors_ctx(&req.call.ctx, pr_sub_id, res.primary_sub_id).await.map_err(crate::routes::lti::after_notify)?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course_id, &res.all_sub_ids, now).await
}
