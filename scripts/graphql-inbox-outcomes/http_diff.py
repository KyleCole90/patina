#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for graphql-inbox-outcomes operations."""
import json
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

HEADERS = ["content-type"]

PSEUDONYMS = {
    "admin": setup["admin_pseudonym_id"],
    "teacher": setup["teacher_pseudonym_id"],
    "student": setup["student_pseudonym_id"],
    "outsider": setup["outsider_pseudonym_id"],
    None: None,
}

Q_GET_CONVERSATIONS = """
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
"""

Q_GET_CONVERSATION_MESSAGES = """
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
"""

Q_REPLY_CONVERSATION = """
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
"""

Q_UPDATE_CONV_PARTS = """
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
"""

Q_USER_INBOX_LABELS = """
  query GetUserInboxLabels($userID: ID!) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        inboxLabels
      }
    }
  }
"""

Q_OUTCOMES_CHILD_GROUPS = """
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
"""

Q_OUTCOMES_FIND_GROUPS = """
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
"""

Q_SEARCH_GROUP_OUTCOMES = """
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
"""

Q_GROUP_DETAIL_SEARCH = """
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
"""

Q_COURSE_RUBRICS = """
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
"""

Q_SHARED_COURSE_RUBRIC = """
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
"""

Q_RUBRIC_PREVIEW = """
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
"""

Q_COURSE_PROFICIENCY = """
  query GetCourseProficiencyRatings($courseID: ID!, $cursor: String) {
    course(id: $courseID) {
      outcomeProficiency {
        proficiencyRatingsConnection(after: $cursor) {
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
"""

Q_ADDR_COMMON_NO_SIS = """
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
"""

Q_ADDR_NO_SIS = """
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
"""

Q_TOTAL_RECIPIENTS = """
  query GetTotalRecipients($userID: ID!, $context: String) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        totalRecipients(context: $context)
      }
    }
  }
"""


def post_gql(base, who, op_name, query, variables):
    h = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    pid = PSEUDONYMS[who]
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    payload = json.dumps({
        "operationName": op_name,
        "query": query,
        "variables": variables,
    }).encode()
    req = urllib.request.Request(base + "/api/graphql", data=payload, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def compare(label, a, b, normalize_fn=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ba, bb = a[2], b[2]
    if normalize_fn:
        ba, bb = normalize_fn(ba), normalize_fn(bb)
    if ba != bb:
        try:
            ja, jb = json.loads(ba), json.loads(bb)
        except ValueError:
            ja, jb = ba, bb
        if ja != jb:
            problems.append(f"body differs:\n    rails: {ba[:600]!r}\n    rust:  {bb[:600]!r}")
        else:
            problems.append(f"body bytes differ:\n    rails: {ba[:600]!r}\n    rust:  {bb[:600]!r}")
    return problems


tid = str(setup["teacher_id"])
sid = str(setup["student_id"])
cid = str(setup["course_id"])
sub_aid = str(setup["sub_account_id"])
c1 = str(setup["conv1_id"])
c2 = str(setup["conv2_id"])
crg = str(setup["course_root_group_id"])
sg1 = str(setup["sub_group1_id"])
sg2 = str(setup["sub_group2_id"])
grg = str(setup["global_root_group_id"])
r1 = str(setup["rubric1_id"])
r2 = str(setup["rubric2_id"])

read_cases = [
    # 1. GetConversationsQuery
    ("GetConversations:teacher:inbox", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "", "filter": None}),
    ("GetConversations:teacher:starred", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "starred", "filter": None}),
    ("GetConversations:teacher:archived", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "archived", "filter": None}),
    ("GetConversations:teacher:sent", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "sent", "filter": None}),
    ("GetConversations:teacher:unread", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "unread", "filter": None}),
    ("GetConversations:teacher:filter_course", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "", "filter": [f"course_{cid}"]}),
    ("GetConversations:teacher:filter_user", "teacher", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": "", "filter": [f"user_{sid}"]}),
    ("GetConversations:student:inbox", "student", "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": sid, "scope": "", "filter": None}),
    ("GetConversations:unauth", None, "GetConversationsQuery", Q_GET_CONVERSATIONS, {"userID": tid, "scope": ""}),

    # 2. GetConversationMessagesQuery + ReplyConversationQuery
    ("GetConvMessages:teacher:c1", "teacher", "GetConversationMessagesQuery", Q_GET_CONVERSATION_MESSAGES, {"conversationID": c1}),
    ("GetConvMessages:student:c1", "student", "GetConversationMessagesQuery", Q_GET_CONVERSATION_MESSAGES, {"conversationID": c1}),
    ("GetConvMessages:outsider_refused:c1", "outsider", "GetConversationMessagesQuery", Q_GET_CONVERSATION_MESSAGES, {"conversationID": c1}),
    ("GetConvMessages:teacher:missing", "teacher", "GetConversationMessagesQuery", Q_GET_CONVERSATION_MESSAGES, {"conversationID": "999999999"}),
    ("ReplyConversation:teacher:c1", "teacher", "ReplyConversationQuery", Q_REPLY_CONVERSATION, {"conversationID": c1, "first": 10}),
    ("ReplyConversation:teacher:participants", "teacher", "ReplyConversationQuery", Q_REPLY_CONVERSATION, {"conversationID": c1, "participants": [sid], "first": 10}),
    ("ReplyConversation:outsider_refused", "outsider", "ReplyConversationQuery", Q_REPLY_CONVERSATION, {"conversationID": c1, "first": 10}),

    # 3. GetUserInboxLabels
    ("GetUserInboxLabels:teacher", "teacher", "GetUserInboxLabels", Q_USER_INBOX_LABELS, {"userID": tid}),
    ("GetUserInboxLabels:student", "student", "GetUserInboxLabels", Q_USER_INBOX_LABELS, {"userID": sid}),

    # 4. LearningOutcomesGroupQuery (Management child groups)
    ("OutcomesChildGroups:teacher:Course", "teacher", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": cid, "type": "Course", "childGroupsCursor": None}),
    ("OutcomesChildGroups:student:Course", "student", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": cid, "type": "Course", "childGroupsCursor": None}),
    ("OutcomesChildGroups:outsider_refused:Course", "outsider", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": cid, "type": "Course", "childGroupsCursor": None}),
    ("OutcomesChildGroups:admin:Account", "admin", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": sub_aid, "type": "Account", "childGroupsCursor": None}),
    ("OutcomesChildGroups:teacher:Group", "teacher", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": sg1, "type": "LearningOutcomeGroup", "childGroupsCursor": None}),
    ("OutcomesChildGroups:outsider_refused:Group", "outsider", "LearningOutcomesGroupQuery", Q_OUTCOMES_CHILD_GROUPS, {"id": sg1, "type": "LearningOutcomeGroup", "childGroupsCursor": None}),

    # 5. LearningOutcomesGroupQuery (Outcomes find groups)
    ("OutcomesFindGroups:teacher:Course", "teacher", "LearningOutcomesGroupQuery", Q_OUTCOMES_FIND_GROUPS, {"id": cid, "type": "Course", "rootGroupId": grg, "includeGlobalRootGroup": True, "parentAccountsCursor": None}),
    ("OutcomesFindGroups:admin:Account", "admin", "LearningOutcomesGroupQuery", Q_OUTCOMES_FIND_GROUPS, {"id": sub_aid, "type": "Account", "rootGroupId": grg, "includeGlobalRootGroup": False, "parentAccountsCursor": None}),
    ("OutcomesFindGroups:outsider_refused", "outsider", "LearningOutcomesGroupQuery", Q_OUTCOMES_FIND_GROUPS, {"id": cid, "type": "Course", "rootGroupId": grg, "includeGlobalRootGroup": False, "parentAccountsCursor": None}),

    # 6. SearchGroupOutcomesQuery & GroupDetailWithSearchQuery
    ("SearchGroupOutcomes:teacher:all", "teacher", "SearchGroupOutcomesQuery", Q_SEARCH_GROUP_OUTCOMES, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "searchQuery": None, "targetGroupId": None}),
    ("SearchGroupOutcomes:teacher:search", "teacher", "SearchGroupOutcomesQuery", Q_SEARCH_GROUP_OUTCOMES, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "searchQuery": "Algebra", "targetGroupId": None}),
    ("SearchGroupOutcomes:teacher:targetGroup", "teacher", "SearchGroupOutcomesQuery", Q_SEARCH_GROUP_OUTCOMES, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "searchQuery": None, "targetGroupId": sg1}),
    ("SearchGroupOutcomes:student", "student", "SearchGroupOutcomesQuery", Q_SEARCH_GROUP_OUTCOMES, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "searchQuery": None, "targetGroupId": None}),
    ("SearchGroupOutcomes:outsider_refused", "outsider", "SearchGroupOutcomesQuery", Q_SEARCH_GROUP_OUTCOMES, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "searchQuery": None, "targetGroupId": None}),
    ("GroupDetailSearch:teacher:imported", "teacher", "GroupDetailWithSearchQuery", Q_GROUP_DETAIL_SEARCH, {"id": crg, "outcomesContextId": cid, "outcomesContextType": "Course", "outcomeIsImported": True, "searchQuery": None, "targetGroupId": sg1}),

    # 7. CourseRubricsQuery, SharedCourseRubricQuery, RubricQuery
    ("CourseRubrics:teacher", "teacher", "CourseRubricsQuery", Q_COURSE_RUBRICS, {"courseId": cid, "after": None}),
    ("CourseRubrics:student", "student", "CourseRubricsQuery", Q_COURSE_RUBRICS, {"courseId": cid, "after": None}),
    ("CourseRubrics:outsider_refused", "outsider", "CourseRubricsQuery", Q_COURSE_RUBRICS, {"courseId": cid, "after": None}),
    ("SharedCourseRubric:teacher:r1", "teacher", "SharedCourseRubricQuery", Q_SHARED_COURSE_RUBRIC, {"courseId": cid, "rubricId": r1}),
    ("SharedCourseRubric:teacher:r2", "teacher", "SharedCourseRubricQuery", Q_SHARED_COURSE_RUBRIC, {"courseId": cid, "rubricId": r2}),
    ("SharedCourseRubric:outsider_refused", "outsider", "SharedCourseRubricQuery", Q_SHARED_COURSE_RUBRIC, {"courseId": cid, "rubricId": r1}),
    ("RubricPreview:teacher:r1", "teacher", "RubricQuery", Q_RUBRIC_PREVIEW, {"id": r1}),
    ("RubricPreview:outsider_refused", "outsider", "RubricQuery", Q_RUBRIC_PREVIEW, {"id": r1}),

    # 8. GetCourseProficiencyRatings
    ("CourseProficiency:teacher", "teacher", "GetCourseProficiencyRatings", Q_COURSE_PROFICIENCY, {"courseID": cid, "cursor": None}),
    ("CourseProficiency:student", "student", "GetCourseProficiencyRatings", Q_COURSE_PROFICIENCY, {"courseID": cid, "cursor": None}),
    ("CourseProficiency:outsider_refused", "outsider", "GetCourseProficiencyRatings", Q_COURSE_PROFICIENCY, {"courseID": cid, "cursor": None}),

    # 9. GetAddressBookRecipientsWithCommonCourses, GetInboxAddressBookRecipients, GetTotalRecipients
    ("AddrBookCommon:teacher:course", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": f"course_{cid}", "search": None, "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:teacher:course_students", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": f"course_{cid}_students", "search": None, "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:teacher:course_observers", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": f"course_{cid}_observers", "search": None, "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:teacher:search", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": f"course_{cid}", "search": "Student", "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:teacher:no_context_search", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": None, "search": "Student", "courseContextCode": ""}),
    ("AddrBookCommon:teacher:sis_true", "teacher", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS.replace("if: false", "if: true"), {"userID": tid, "context": f"course_{cid}", "search": "Student", "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:student:course", "student", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": sid, "context": f"course_{cid}", "search": None, "courseContextCode": f"course_{cid}"}),
    ("AddrBookCommon:other_user_refused", "outsider", "GetAddressBookRecipientsWithCommonCourses", Q_ADDR_COMMON_NO_SIS, {"userID": tid, "context": f"course_{cid}", "search": None, "courseContextCode": f"course_{cid}"}),
    ("AddrBook:teacher:course", "teacher", "GetInboxAddressBookRecipients", Q_ADDR_NO_SIS, {"userID": tid, "context": f"course_{cid}", "search": None, "courseContextCode": f"course_{cid}"}),
    ("TotalRecipients:teacher:course", "teacher", "GetTotalRecipients", Q_TOTAL_RECIPIENTS, {"userID": tid, "context": f"course_{cid}"}),
    ("TotalRecipients:teacher:students", "teacher", "GetTotalRecipients", Q_TOTAL_RECIPIENTS, {"userID": tid, "context": f"course_{cid}_students"}),
    ("TotalRecipients:student:course", "student", "GetTotalRecipients", Q_TOTAL_RECIPIENTS, {"userID": sid, "context": f"course_{cid}"}),
    ("TotalRecipients:apollo", "teacher", "GetTotalRecipients",
     """query GetTotalRecipients($userID: ID!, $context: String) {
       legacyNode(_id: $userID, type: User) {
         ... on User { id totalRecipients(context: $context) __typename }
         __typename
       }
     }""",
     {"userID": tid, "context": f"course_{cid}"}),
    ("GetUserInboxLabels:apollo", "teacher", "GetUserInboxLabels",
     """query GetUserInboxLabels($userID: ID!) {
       legacyNode(_id: $userID, type: User) {
         ... on User { id inboxLabels __typename }
         __typename
       }
     }""",
     {"userID": tid}),
]

same = diffs = 0
for label, who, op, q, v in read_cases:
    a = post_gql(rails, who, op, q, v)
    b = post_gql(rust, who, op, q, v)
    probs = compare(label, a, b)
    if probs:
        diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1

# Write parity: UpdateConversationParticipants on twin conversations + refused outsider + missing conv
def norm_cp(raw_bytes):
    d = json.loads(raw_bytes)
    p = (d.get("data") or {}).get("updateConversationParticipants")
    if isinstance(p, dict) and isinstance(p.get("conversationParticipants"), list):
        for cp in p["conversationParticipants"]:
            cp["_id"] = "<CP_ID>"
            cp["id"] = "<CP_GID>"
    return json.dumps(d, sort_keys=False).encode()

cwr = str(setup["conv_wr_id"])
cwu = str(setup["conv_wu_id"])
write_cases = [
    ("UpdateConvParts:outsider_refused", "outsider",
     {"conversationIds": [cwr], "starred": True},
     {"conversationIds": [cwu], "starred": True}),
    ("UpdateConvParts:missing_conv", "teacher",
     {"conversationIds": ["999999999"], "starred": True},
     {"conversationIds": ["999999999"], "starred": True}),
    ("UpdateConvParts:teacher_star_read", "teacher",
     {"conversationIds": [cwr], "starred": True, "workflowState": "read"},
     {"conversationIds": [cwu], "starred": True, "workflowState": "read"}),
    ("UpdateConvParts:teacher_unstar_archive", "teacher",
     {"conversationIds": [cwr], "starred": False, "workflowState": "archived"},
     {"conversationIds": [cwu], "starred": False, "workflowState": "archived"}),
]

w_same = w_diffs = 0
for label, who, vr, vu in write_cases:
    a = post_gql(rails, who, "UpdateConversationParticipants", Q_UPDATE_CONV_PARTS, vr)
    b = post_gql(rust, who, "UpdateConversationParticipants", Q_UPDATE_CONV_PARTS, vu)
    probs = compare(label, a, b, normalize_fn=norm_cp)
    if probs:
        w_diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        w_same += 1

print(f"reads: {same} same, {diffs} differ | writes: {w_same} same, {w_diffs} differ | total: {same + w_same}/{same + diffs + w_same + w_diffs}")
sys.exit(1 if (diffs + w_diffs) > 0 else 0)
