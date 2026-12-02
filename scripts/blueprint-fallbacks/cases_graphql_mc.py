"""Gate 1 cases for Area I: GraphQL GetModuleItemsQuery, DeleteOutcomeLinks, MasterCourses API."""

DB_QUERIES = [
    "SELECT id, workflow_state FROM public.learning_outcomes ORDER BY id",
    "SELECT id, content_type, content_id, workflow_state FROM public.content_tags WHERE tag_type = 'learning_outcome_link' ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]

GET_MODULE_ITEMS_QUERY = """
  query GetModuleItemsQuery($moduleId: ID!, $cursor: String, $first: Int) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: $first, after: $cursor) {
          edges {
            cursor
            node {
              _id
              id
              url
              moduleItemUrl
              title
              published
              indent
              newTab
              position
              masterCourseRestrictions {
                content
                points
                availabilityDates
                settings
                dueDates
                all
              }
              content {
                ... on Assignment {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  graded
                  dueAt(applyOverrides: false)
                  lockAt(applyOverrides: false)
                  unlockAt(applyOverrides: false)
                  isNewQuiz
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  assignmentOverrides(first: 100) {
                    edges {
                      cursor
                      node {
                        _id
                        dueAt
                        lockAt
                        unlockAt
                        set {
                          ... on AdhocStudents {
                            students {
                              id
                            }
                          }
                          ... on Course {
                            courseId: id
                          }
                          ... on Group {
                            groupId: id
                          }
                          ... on Section {
                            sectionId: id
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on Discussion {
                  _id
                  id
                  title
                  type: __typename
                  lockAt
                  todoDate
                  discussionType
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                  replyToEntryRequiredCount
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                  checkpoints {
                    dueAt(applyOverrides: true)
                    name
                    tag
                    assignedToDates {
                      id
                      dueAt
                      unlockAt
                      lockAt
                      title
                      base
                      set {
                        id
                        type
                      }
                    }
                  }
                  assignment {
                    _id
                    dueAt(applyOverrides: false)
                    assignmentOverrides(first: 100) {
                      edges {
                        cursor
                        node {
                          _id
                          dueAt
                          lockAt
                          unlockAt
                          set {
                            ... on AdhocStudents {
                              students {
                                id
                              }
                            }
                            ... on Course {
                              courseId: id
                            }
                            ... on Group {
                              groupId: id
                            }
                            ... on Section {
                              sectionId: id
                            }
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                }
                ... on File {
                  _id
                  id
                  title: displayName
                  type: __typename
                  contentType
                  size
                  thumbnailUrl
                  url
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  fileState
                  locked
                  lockAt
                  unlockAt
                  graded
                }
                ... on Page {
                  _id
                  id
                  title
                  canUnpublish
                  type: __typename
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                }
                ... on Quiz {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on ExternalUrl {
                  title
                  type: __typename
                  canUnpublish
                  newTab
                  graded
                }
                ... on ModuleExternalTool {
                  title
                  type: __typename
                  canUnpublish
                  graded
                }
                ... on ExternalTool {
                  type: __typename
                  canUnpublish
                  graded
                }
                ... on SubHeader {
                  title
                  type: __typename
                }
              }
            }
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
      }
    }
  }
"""

DELETE_OUTCOME_LINKS_MUTATION = """
mutation DeleteOutcomeLinks($input: DeleteOutcomeLinksInput!) {
  deleteOutcomeLinks(input: $input) {
    deletedOutcomeLinkIds
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"""


def cases(s):
    cid = s["child_id"]
    sid = s["sub_id"]
    cm_id = s["good_cm_id"]
    return [
        # 1. GetModuleItemsQuery on master & child courses (session auth so Rust serves /api/graphql)
        ("teacher_session", "POST", "/api/graphql", {
            "operationName": "GetModuleItemsQuery",
            "query": GET_MODULE_ITEMS_QUERY,
            "variables": {"moduleId": str(s["m_mod_id"]), "first": 20},
        }),
        ("teacher_session", "POST", "/api/graphql", {
            "operationName": "GetModuleItemsQuery",
            "query": GET_MODULE_ITEMS_QUERY,
            "variables": {"moduleId": str(s["c_mod_id"]), "first": 20},
        }),
        ("outsider_session", "POST", "/api/graphql", {
            "operationName": "GetModuleItemsQuery",
            "query": GET_MODULE_ITEMS_QUERY,
            "variables": {"moduleId": str(s["c_mod_id"]), "first": 20},
        }),
        (None, "POST", "/api/graphql", {
            "operationName": "GetModuleItemsQuery",
            "query": GET_MODULE_ITEMS_QUERY,
            "variables": {"moduleId": str(s["c_mod_id"]), "first": 20},
        }),

        # 2. DeleteOutcomeLinks on blueprint child outcome (locked vs unlocked)
        ("teacher_session", "POST", "/api/graphql", {
            "operationName": "DeleteOutcomeLinks",
            "query": DELETE_OUTCOME_LINKS_MUTATION,
            "variables": {"input": {"ids": [str(s["c_out_l_link_id"])]}},
        }),
        ("teacher_session", "POST", "/api/graphql", {
            "operationName": "DeleteOutcomeLinks",
            "query": DELETE_OUTCOME_LINKS_MUTATION,
            "variables": {"input": {"ids": [str(s["c_out_u_link_id"])]}},
        }),

        # 3. MasterCourses imports index/show/details
        ("teacher", "GET", f"/api/v1/courses/{cid}/blueprint_subscriptions/{sid}/migrations", None),
        ("teacher", "GET", f"/api/v1/courses/{cid}/blueprint_subscriptions/{sid}/migrations/{cm_id}", None),
        ("teacher", "GET", f"/api/v1/courses/{cid}/blueprint_subscriptions/{sid}/migrations/{cm_id}/details", None),
        ("outsider", "GET", f"/api/v1/courses/{cid}/blueprint_subscriptions/{sid}/migrations", None),
        (None, "GET", f"/api/v1/courses/{cid}/blueprint_subscriptions/{sid}/migrations", None),
    ]
