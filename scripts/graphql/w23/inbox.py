"""GetAddressBookRecipientsWithCommonCourses and GetInboxAddressBookRecipients."""
from base64 import urlsafe_b64encode
CASES = []


def bookmark(value):
    return "bookmark:" + urlsafe_b64encode(json.dumps(value, separators=(",", ":")).encode()).decode().rstrip("=")


def query(label, role="teacher", doc="DOC_ADDR_APOLLO_NO_SIS", **fields):
    v = dict(userID=str(S.get(role + "_id", S["teacher_id"])), courseContextCode=f"course_{S['book_course']}", **fields)
    CASES.append((label, "ops_inbox_outcomes.rs", doc, v, S.get(role + "_pid"), "w"))


course = f"course_{S['book_course']}"
for name, props in (("all", {}), ("course", dict(context=course)), ("search", dict(search="Recipient")),
                    ("students", dict(context=course + "_students")), ("courses", dict(search="Page"))):
    query(name, **props)
    query(name + "-common", doc="DOC_ADDR_COMMON_NO_SIS_PLAIN", **props)
    query(name + "-sis", doc="DOC_ADDR_APOLLO_SIS", **props)
for role in ("outsider", "student", "logged-out"):
    query(role, role, context=course)
for key, token in (("first", "first"), ("numeric", "2"), ("bad", "wrong"), ("bad64", "bookmark:..."),
                   ("leaf", bookmark(S["book_users"][19])), ("context", bookmark(19)),
                   ("merged", bookmark(["courses:default", S["book_users"][19]]))):
    query(key + "-users", context=course, afterUser=token)
    query(key + "-all", afterContext=token, afterUser=token)
for index in (0, 4, 19, 24):
    leaf = S["book_users"][index]
    merged = bookmark(["courses:default", leaf])
    query(f"page-class-{index}", context=course + "_students", afterUser=bookmark(leaf))
    query(f"page-global-{index}", afterUser=merged, afterContext=bookmark(index))
    query(f"page-search-{index}", search="Recipient", afterUser=merged)
query("page-empty", afterUser=bookmark(["self", ["Teacher, W22", S["teacher_id"]]]))
