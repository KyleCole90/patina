import os, json
HERE = "/scratch/wt/w22-graphql/rust/scripts/graphql/w22"
DD = json.load(open(os.path.join(HERE, "../../graphql-discussions/docs.json")))
GQ = DD["GetDiscussionQuery_apollo"]
t, st = S["teacher_pid"], S["student_pid"]
def gq(topic):
    return {"discussionID": str(S[topic]), "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True,
            "userSearchId": None, "filter": "all", "unreadBefore": None}
NOC = f"SET session_replication_role = replica; DELETE FROM courses WHERE id={S['course']};"
CASES = [
 ("noctx-teacher", "", GQ, gq("t_half"), t, "w", NOC),
 ("noctx-student", "", GQ, gq("t_half"), st, "w", NOC),
]
