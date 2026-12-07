"""Gate 1 flows for cp18-tail. Each flow is (name, fn(side)); seed.rb's ids in s."""

XHR = {"X-Requested-With": "XMLHttpRequest", "Accept": "application/json, text/javascript, */*; q=0.01"}


def items(s):
    """`item_redirect`: every content type, behind each kind of lock, per user."""
    F = []
    c = s["course"]
    every = sorted(s["items"])
    for who in ("s1", "s2", "t", "o"):
        for k in every:
            F.append((f"item {k} as {who}", lambda d, k=k, w=who: d.req("GET", f"/courses/{c}/modules/items/{s['items'][k]}", who=w)))
    for k in ("a1", "p5", "url"):
        F.append((f"item {k} as outsider", lambda d, k=k: d.req("GET", f"/courses/{c}/modules/items/{s['items'][k]}", who="u")))
        F.append((f"item {k} anon", lambda d, k=k: d.req("GET", f"/courses/{c}/modules/items/{s['items'][k]}")))
    for k in sorted(s["pub"]):
        F.append((f"public {k} anon", lambda d, k=k: d.req("GET", f"/courses/{s['pub_course']}/modules/items/{s['pub'][k]}")))
        F.append((f"public {k} as outsider", lambda d, k=k: d.req("GET", f"/courses/{s['pub_course']}/modules/items/{s['pub'][k]}", who="u")))
    # two visits: the second finds what the first created and evaluated
    F.append(("item a1 twice as s1", lambda d: [d.req("GET", f"/courses/{c}/modules/items/{s['items']['a1']}", who="s1") for _ in range(2)]))
    F.append(("item q1 then p1 as s1", lambda d: [d.req("GET", f"/courses/{c}/modules/items/{s['items'][k]}", who="s1") for k in ("q1", "p1", "q1")]))
    return F


def progress(s):
    F = []
    for pid in ("done", "queued"):
        for who in ("t", "s1", None):
            F.append((f"show {pid} as {who}", lambda d, p=pid, w=who: d.req("GET", f"/api/v1/progress/{s[p]}", who=w, accept="application/json")))
    F.append(("cancel queued as t", lambda d: d.req("POST", f"/api/v1/progress/{s['queued']}/cancel", who="t", form={"message": "stop"}, accept="application/json")))
    F.append(("cancel queued as s1", lambda d: d.req("POST", f"/api/v1/progress/{s['queued']}/cancel", who="s1", accept="application/json")))
    return F


def saml(s):
    F = []
    path = f"/accounts/{s['root']}/authentication_providers"
    F.append(("index as admin", lambda d: d.req("GET", path, who="admin")))
    F.append(("index twice as admin", lambda d: [d.req("GET", path, who="admin") for _ in range(2)]))
    F.append(("index as teacher", lambda d: d.req("GET", path, who="t")))
    F.append(("index anon", lambda d: d.req("GET", path)))
    return F


def referer(s):
    F = []
    c = s["course"]
    ref = {"Referer": f"http://www.example.com/courses/{c}/discussion_topics/{s['d1']}"}
    form = {"rubric_association[rubric_id]": "999999", "rubric_association[association_type]": "Course",
            "rubric_association[association_id]": str(c), "rubric_association[purpose]": "bookmark"}
    F.append(("assoc 404 xhr referer", lambda d: d.req("POST", f"/courses/{c}/rubric_associations", who="t", form=form, headers={**XHR, **ref})))
    F.append(("assoc 404 xhr", lambda d: d.req("POST", f"/courses/{c}/rubric_associations", who="t", form=form, headers=XHR)))
    F.append(("assoc 404 html referer", lambda d: d.req("POST", f"/courses/{c}/rubric_associations", who="t", form=form, headers=ref)))
    F.append(("assoc ok xhr referer", lambda d: d.req("POST", f"/courses/{c}/rubric_associations", who="t",
                                                     form={**form, "rubric_association[rubric_id]": str(s["rubric"])}, headers={**XHR, **ref})))
    return F


def calendar(s):
    F = []
    path = f"/api/v1/calendar_events/assignment_{s['cal']}"
    for v in ("2012-01-09 12:00:00", "2012-01-09T12:00:00Z", "2012-01-09T05:00:00-07:00", "2012-01-09", "Jan 9 2012 3pm",
              "garbage", "", "2012-13-45 99:00"):
        F.append((f"start_at {v!r} as t", lambda d, v=v: d.req("PUT", path, who="t", form={"calendar_event[start_at]": v}, accept="application/json")))
    F.append(("start_at as s1", lambda d: d.req("PUT", path, who="s1", form={"calendar_event[start_at]": "2012-01-09 12:00:00"}, accept="application/json")))
    F.append(("start_at anon", lambda d: d.req("PUT", path, form={"calendar_event[start_at]": "2012-01-09 12:00:00"}, accept="application/json")))
    return F


SETS = {"items": items, "progress": progress, "saml": saml, "referer": referer, "calendar": calendar}
