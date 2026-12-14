"""Wave 25 UpdateDiscussionTopic cases (w25/seed.rb). From this directory:
FULL=1 python3 ../w22/probe.py udt.py"""
from pathlib import Path
from runpy import run_path

base = run_path(str(Path("../w22/cases.py")), init_globals={"S": S})
UNG = base["UNG"]
F, D = "ops_wave10.rs", "DOC_UPDATE_TOPIC_APOLLO"
t, st, op = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
CASES = []


def edit(label, topic, pid=t, sql="", **fields):
    CASES.append((label, F, D, dict(UNG, discussionTopicId=str(S[topic]), **fields), pid, "w", sql))


def bare(label, topic, pid=t, sql="", **fields):
    CASES.append((label, F, D, dict(discussionTopicId=str(S[topic]), **fields), pid, "w", sql))


bare("notify-plain", "u1", notifyUsers=True)
edit("notify-plain-full", "u1", notifyUsers=True, title="t", message="<p>changed</p>")
bare("publish-bare", "pub_u", published=True)
edit("publish-full", "pub_u", title="Published now", message="<p>pub</p>")
edit("publish-delayed", "pub_ud", title="Unpublished later", message="<p>body</p>", delayedPostAt="2027-01-01T00:00:00Z")
edit("publish-locked", "pub_lock", title="Unpublished locked", message="<p>body</p>", lockAt="2026-01-01T00:00:00Z")
bare("publish-student", "pub_u", pid=st, published=True)
bare("unpublish-replied", "replied", published=False)
bare("unpublish-ann", "ann1", published=False)
bare("group-title", "gtopic", title="Group renamed")
edit("group-full", "gtopic", title="Group renamed", message="<p>g2</p>")
bare("group-student", "gtopic", pid=st, title="x")
bare("ann-locked", "ann_locked", title="Locked ann 2", message="<p>l2</p>")
# announcements
a1 = S["ann1"]
delayed = f"UPDATE discussion_topics SET workflow_state='post_delayed', delayed_post_at='2027-01-01', unlock_at='2027-01-01' WHERE id={a1};"
bare("ann-delayed-edit", "ann1", sql=delayed, title="Later", message="<p>later</p>")
bare("ann-delayed-now", "ann1", sql=delayed, message="<p>now</p>", delayedPostAt=None)
bare("ann-delayed-notify", "ann1", sql=delayed, message="<p>n</p>", notifyUsers=True)
bare("ann-locked-notify", "ann_locked", message="<p>l3</p>", notifyUsers=True)
bare("ann-past-lock-notify", "ann1", message="<p>p</p>", lockAt="2026-01-01T00:00:00Z", notifyUsers=True)
bare("ann-sections", "ann1", message="<p>s</p>", specificSections=str(S["section"]))
bare("ann-sections-all", "ann1", message="<p>s</p>", specificSections="all")
# immediate policies, so the broadcasts write messages
IMM = ("INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at) "
       "SELECT n.id, cc.id, 'immediately', now(), now() FROM notifications n CROSS JOIN communication_channels cc "
       "WHERE n.name IN ('New Discussion Topic', 'New Announcement', 'Announcement Created By You') AND cc.workflow_state = 'active' "
       f"AND cc.user_id IN ({S['student_id']}, (SELECT user_id FROM pseudonyms WHERE id = {t})) ON CONFLICT DO NOTHING;"
       f"UPDATE users SET workflow_state = 'registered' WHERE id IN ({S['student_id']}, (SELECT user_id FROM pseudonyms WHERE id = {t}));")
bare("publish-bare-msg", "pub_u", sql=IMM, published=True)
edit("publish-full-msg", "pub_u", sql=IMM, title="Published now", message="<p>pub <b>bold</b></p>")
edit("publish-full-anon", "pub_u", sql=IMM, title="Published now", anonymousState="partial_anonymity")
bare("publish-nogc-msg", "pub_u", sql=IMM, published=True, message="<p>m</p>")
bare("ann-locked-notify-msg", "ann_locked", sql=IMM, message="<p>l3</p>", notifyUsers=True)
# announcement lock rules: an unlocked announcement in a course that locks them
unlock = f"UPDATE discussion_topics SET locked = false WHERE id = {S['ann_locked']};"
bare("ann-lock-rules", "ann_locked", sql=unlock, message="<p>l4</p>")
edit("ann-lock-rules-full", "ann_locked", sql=unlock, title="Locked ann", message="<p>l5</p>", specificSections="all")
bare("ann-lock-rules-unlock", "ann_locked", sql=unlock, message="<p>l6</p>", locked=False)
edit("ann-sections-all-full", "ann1", title="Ann", message="<p>s</p>", specificSections="all")
# group topics
bare("group-message", "gtopic", message="<p>g3</p>")
edit("group-ui", "gtopic", title="Group topic", message="<p>g4</p>", lockAt="2027-02-01T00:00:00Z")
edit("group-delay", "gtopic", title="Group topic", message="<p>g</p>", delayedPostAt="2027-01-01T00:00:00Z")
edit("group-unpublish", "gtopic", title="Group topic", message="<p>g</p>", published=False)
bare("group-outsider", "gtopic", pid=op, title="x")
bare("group-logged-out", "gtopic", pid=None, title="x")
bare("group-overrides", "gtopic", ungradedDiscussionOverrides=[{"studentIds": [str(S["student_id"])]}])
