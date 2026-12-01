import json, os
# the frontend's exact document; Rust serves only documents it recognizes
Q = json.load(open(os.path.join("rust/scripts/graphql-discussions/docs_mutations.json")))["CreateDiscussionEntry_plain"]
steps = [
    ("first graded entry", "POST", "/api/graphql",
     {"operationName": "CreateDiscussionEntry", "query": Q, "variables": {"discussionTopicId": "{topic}", "message": "<p>first</p>"}}, "student"),
]
mask = {"_id", "id", "createdAt", "updatedAt", "editedAt", "anonymousAuthor"}
