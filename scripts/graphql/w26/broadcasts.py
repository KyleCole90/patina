"""Use w22/probe.py with w25/seed.rb and w26/seed.rb."""
from runpy import run_path
base = run_path("../w22/cases.py", init_globals={"S": S})
t, st, outside = (S[k + "_pid"] for k in ("teacher", "student", "outsider"))
CASES = []


def create(label, context="course", pid=t, sql="", **fields):
    args = dict(contextId=str(S[context]), contextType="Course" if context == "course" else "Group",
                title="Broadcast", message="<p>Topic</p>", published=True, discussionType="threaded")
    args.update(fields)
    CASES.append((label, "ops_wave10.rs", "DOC_CREATE_TOPIC_APOLLO", args, pid, "w", sql))


# Rails memoizes notification names. Run the absent-notice fixture first
# on a freshly started Rails server.
asg = dict(base["BASEV"]["assignment"], courseId=str(S["course"]), name="Broadcast")
asg.pop("setAssignment")
# Remove dependent policies too, as in a fixture without the notification.
no_notice = """DELETE FROM notification_policies WHERE notification_id IN
    (SELECT id FROM notifications WHERE name='New Discussion Topic');
    DELETE FROM notifications WHERE name='New Discussion Topic';"""
create("graded-no-notify", assignment=asg, sql=no_notice)
create("graded-group-no-notify", "group_id", assignment=dict(asg, courseId=str(S["group_id"])),
       sql=no_notice)

for name, pid in (("teacher", t), ("student", st), ("outsider", outside), ("out", None)):
    create("group-ann-" + name, "group_id", pid, isAnnouncement=True)
    create("override-" + name, pid=pid, ungradedDiscussionOverrides=[{"studentIds": [str(S["student_id"])]}])
create("group-delay", "group_id", isAnnouncement=True, delayedPostAt="2027-01-01T00:00:00Z")
create("group-override", "group_id", ungradedDiscussionOverrides=[{"studentIds": [str(S["student_id"])]}])
create("group-set", groupCategoryId=str(S["gcat"]))
create("graded", assignment=asg)
create("graded-ann", isAnnouncement=True, assignment=asg)
create("graded-group", "group_id", assignment=dict(asg, courseId=str(S["group_id"])))

immediate = run_path("../w25/udt.py", init_globals={"S": S})["IMM"]
create("group-email", "group_id", sql=immediate, isAnnouncement=True)
create("group-email-student", "group_id", st, sql=immediate, isAnnouncement=True)
create("group-set-email", sql=immediate, groupCategoryId=str(S["gcat"]))
create("override-email", sql=immediate, ungradedDiscussionOverrides=[{"studentIds": [str(S["student_id"])]}])
account_group = f"UPDATE groups SET context_type='Account',context_id=root_account_id WHERE id={S['group_id']};"
for announce in (False, True):
    create("account-group-" + str(announce), "group_id", st, sql=account_group + immediate, isAnnouncement=announce)
    create("account-group-teacher-" + str(announce), "group_id", t, sql=account_group + immediate, isAnnouncement=announce)
