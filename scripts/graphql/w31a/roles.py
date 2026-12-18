# shared by the w31a case files (exec'd by probe.py with S in scope)
WHO = [("teacher", S["teacher_pid"]), ("ta", S["ta_pid"]), ("student", S["student_pid"]), ("student2", S["student2_pid"]),
       ("observer", S["observer_pid"]), ("admin", S["admin_pid"]), ("outsider", S["outsider_pid"]), ("anon", None)]
T, G, C = str(S["topic"]), str(S["graded_topic"]), str(S["course"])
GW = str(S["graded_write_topic"])
TP, SP = S["teacher_pid"], S["student_pid"]
BAD = [("missing", "999999"), ("garbage", "abc"), ("global", "10000000000999"), ("relay", "RGlzY3Vzc2lvbi0x")]


def roles(label, d, v, w=None, pids=WHO):
    for n, pid in pids:
        CASES.append((f"{label}-{n}", d, v, pid) + (("w",) if w else ()))


def bad_ids(label, d, key, v, pid=None, w=None):
    for n, x in BAD:
        CASES.append((f"{label}-{n}", d, dict(v, **{key: x}), pid or TP) + (("w",) if w else ()))
