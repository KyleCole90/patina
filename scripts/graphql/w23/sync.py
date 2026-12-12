"""An edit without an AssignmentUpdate still syncs an existing assignment."""
from runpy import run_path

dates = run_path("dates.py", init_globals={"S": S})
CASES = []


def probe(label, topic="g1", *, omit=(), changes=None, pid="teacher_pid", sql=""):
    v = dates["v"](topic, top=changes)
    for k in ("assignment", *omit):
        v.pop(k, None)
    CASES.append((label, dates["file"], dates["update"], v, S[pid] if pid else None, "w", sql))


probe("sync")
probe("sync-no-category", omit=("groupCategoryId",))
probe("sync-no-title", omit=("title",))
probe("sync-no-message", omit=("message",))
probe("sync-no-group-message", omit=("message", "groupCategoryId"))
probe("sync-admin-lock", changes={"locked": True})
probe("sync-no-permission", pid="outsider_pid")
probe("sync-student", pid="student_pid")
probe("sync-logged-out", pid=None)
probe("sync-clear-absent-checkpoints", changes={"setCheckpoints": False})
probe("sync-ungraded-clear-checkpoints", "u1", changes={"setCheckpoints": False})
for topic in ("g1", "u1"):
    probe(f"sync-unlock-{topic}", topic,
          sql=f"UPDATE discussion_topics SET locked=TRUE WHERE id={S[topic]}")
    probe(f"sync-unpublish-{topic}", topic, changes={"published": False})
