#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for graphql-modules operations."""

import json
import sys
import urllib.error
import urllib.request

DOC_GET_MODULE_ITEMS = """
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

DOC_PEER_REVIEWS_PLAIN = """
  query GetCourseModulesForPeerReviews($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      modulesConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          moduleItems {
            content {
              ... on Assignment {
                name
                _id
                peerReviews {
                  anonymousReviews
                  count
                  pointsPossible
                }
                peerReviewSubAssignment {
                  dueAt
                }
                assessmentRequestsForCurrentUser {
                  id: _id
                  anonymousId
                  available
                  createdAt
                  workflowState
                  user {
                    id: _id
                    name
                  }
                  anonymizedUser {
                    id: _id
                    name
                  }
                }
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
"""

DOC_PEER_REVIEWS_APOLLO = """
  query GetCourseModulesForPeerReviews($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      modulesConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          moduleItems {
            content {
              ... on Assignment {
                name
                _id
                peerReviews {
                  anonymousReviews
                  count
                  pointsPossible
                  __typename
                }
                peerReviewSubAssignment {
                  dueAt
                  __typename
                }
                assessmentRequestsForCurrentUser {
                  id: _id
                  anonymousId
                  available
                  createdAt
                  workflowState
                  user {
                    id: _id
                    name
                    __typename
                  }
                  anonymizedUser {
                    id: _id
                    name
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
"""


def post_gql(base_url, pseudonym_id, op_name, query, variables):
    payload = json.dumps({
        "operationName": op_name,
        "query": query,
        "variables": variables,
    }).encode()
    headers = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    if pseudonym_id is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym_id)
    req = urllib.request.Request(
        f"{base_url}/api/graphql",
        data=payload,
        headers=headers,
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            return resp.status, json.loads(raw)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw


def main():
    rails_url, rust_url, setup_path = sys.argv[1], sys.argv[2], sys.argv[3]
    with open(setup_path) as f:
        s = json.load(f)

    pseudonyms = {
        "teacher": s["teacher"]["pseudonym_id"],
        "student1": s["student1"]["pseudonym_id"],
        "outsider": s["outsider"]["pseudonym_id"],
        None: None,
    }

    cases = [
        (
            "GetModuleItemsQuery all item types (teacher)",
            "teacher",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["module_all_id"]), "first": 50},
        ),
        (
            "GetModuleItemsQuery paginated page 1 (first: 5)",
            "teacher",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["module_all_id"]), "first": 5},
        ),
        (
            "GetModuleItemsQuery module overrides (teacher)",
            "teacher",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["module_ov_id"]), "first": 50},
        ),
        (
            "GetModuleItemsQuery blueprint master course (teacher)",
            "teacher",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["bp_module_id"]), "first": 50},
        ),
        (
            "GetModuleItemsQuery blueprint child course (teacher)",
            "teacher",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["bp_child_module_id"]), "first": 50},
        ),
        (
            "GetModuleItemsQuery unauthorized outsider",
            "outsider",
            "GetModuleItemsQuery",
            DOC_GET_MODULE_ITEMS,
            {"moduleId": str(s["module_all_id"]), "first": 50},
        ),
        (
            "GetCourseModulesForPeerReviews plain (student1)",
            "student1",
            "GetCourseModulesForPeerReviews",
            DOC_PEER_REVIEWS_PLAIN,
            {"courseId": str(s["pr_course_id"]), "cursor": None},
        ),
        (
            "GetCourseModulesForPeerReviews apollo __typename (student1)",
            "student1",
            "GetCourseModulesForPeerReviews",
            DOC_PEER_REVIEWS_APOLLO,
            {"courseId": str(s["pr_course_id"]), "cursor": None},
        ),
        (
            "GetCourseModulesForPeerReviews apollo (teacher)",
            "teacher",
            "GetCourseModulesForPeerReviews",
            DOC_PEER_REVIEWS_APOLLO,
            {"courseId": str(s["pr_course_id"]), "cursor": None},
        ),
        (
            "GetCourseModulesForPeerReviews unauthorized outsider",
            "outsider",
            "GetCourseModulesForPeerReviews",
            DOC_PEER_REVIEWS_APOLLO,
            {"courseId": str(s["pr_course_id"]), "cursor": None},
        ),
        (
            "GetCourseModulesForPeerReviews unauthenticated",
            None,
            "GetCourseModulesForPeerReviews",
            DOC_PEER_REVIEWS_APOLLO,
            {"courseId": str(s["pr_course_id"]), "cursor": None},
        ),
        (
            "GetQuizzesQuery with New Quizzes LTI (teacher)",
            "teacher",
            "GetQuizzesQuery",
            """
              query GetQuizzesQuery($courseId: ID!, $searchTerm: String, $after: String) {
                course: legacyNode(_id: $courseId, type: Course) {
                  ... on Course {
                    quizzesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
                      nodes {
                        _id
                        id
                        title
                        pointsPossible
                        published
                        quizType
                      }
                      pageInfo {
                        hasNextPage
                        hasPreviousPage
                        endCursor
                        startCursor
                      }
                    }
                  }
                }
              }
            """,
            {"courseId": str(s["course_id"]), "searchTerm": None, "after": None},
        ),
    ]

    passed = 0
    for label, role, op_name, query, variables in cases:
        pid = pseudonyms[role]
        st_r, body_r = post_gql(rails_url, pid, op_name, query, variables)
        st_u, body_u = post_gql(rust_url, pid, op_name, query, variables)
        if st_r == st_u and body_r == body_u:
            print(f"PASS  {label} (status={st_r})")
            passed += 1
        else:
            print(f"FAIL  {label} (rails={st_r}, rust={st_u})")
            s_r = json.dumps(body_r, indent=2, sort_keys=False)
            s_u = json.dumps(body_u, indent=2, sort_keys=False)
            import difflib
            diff = list(difflib.unified_diff(
                s_r.splitlines(), s_u.splitlines(), fromfile="rails", tofile="rust", lineterm=""
            ))
            print("\n".join(diff[:120]))
            if len(diff) > 120:
                print(f"... ({len(diff) - 120} more diff lines)")

    print(f"\nParity: {passed}/{len(cases)} identical")
    sys.exit(0 if passed == len(cases) else 1)


if __name__ == "__main__":
    main()
