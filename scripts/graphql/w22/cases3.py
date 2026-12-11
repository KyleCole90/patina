import re
SRC = open("/scratch/wt/w22-graphql/rust/scripts/graphql-inbox-outcomes/http_diff.py").read()
def q(name):
    return re.search(name + r' = """(.*?)"""', SRC, re.S).group(1)
QM, QC = q("Q_GET_CONVERSATION_MESSAGES"), q("Q_GET_CONVERSATIONS")
t, st, op = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
CASES = []
for who, pid in (("teacher", t), ("student", st), ("outsider", op)):
    CASES.append((f"conv-msgs-{who}", "", QM, {"conversationID": str(S["conversation"])}, pid))
CASES.append(("convs-teacher", "", QC, {"userID": str(S["teacher_id"]), "scope": "", "filter": None}, t))
