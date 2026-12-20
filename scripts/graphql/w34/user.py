"""Use the w31a seed so the owner has populated inbox threads."""
CASES = []
for role in ("teacher", "student", "observer", "admin", "student2"):
    query = """{ user(id:"%s") {
      conversationsConnection(first:2) {
        edges { cursor node {
          _id id updatedAt label subscribed workflowState userId
          user { id } conversation { id } messages(first:2) { __typename }
        } }
        pageInfo { endCursor hasNextPage }
      }
      groupMemberships { _id state createdAt updatedAt group { id } user { id } }
      discussionParticipantsConnection(first:2) { nodes { id } pageInfo { totalCount } }
    } }""" % S["student_id"]
    CASES.append((role + "-student", query, {}, S[role + "_pid"]))
    query = """{ user(id:"%s") {
      recipients { sendMessagesAll contextsConnection(first:2) { nodes { id } } }
      recipientsObservers(contextCode:"course_%s",recipientIds:["%s"]) { nodes { id } }
    } }""" % (S[role + "_id"], S["course"], S["student_id"])
    CASES.append((role + "-address-book", query, {}, S[role + "_pid"]))
