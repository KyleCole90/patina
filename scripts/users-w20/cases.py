"""Gate 1 flows for the wave 20 users area. Each flow is (name, fn(side)); seed.rb's ids in s."""

J = "application/json"

def show(s):
    F = []
    for who in ("admin", "t", "s1", "s2", "o", "u", None):
        for tgt in ("s1", "s2", "t"):
            F.append((f"users#show {tgt} as {who}", lambda d, w=who, x=tgt: d.req("GET", f"/users/{s[x]}", who=w)))
    F.append(("users#show in account", lambda d: d.req("GET", f"/accounts/{s['root']}/users/{s['s1']}", who="admin")))
    for who in ("admin", "s1", None):
        F.append((f"users#edit as {who}", lambda d, w=who: d.req("GET", f"/users/{s['s1']}/edit", who=w)))
        F.append((f"account users#edit as {who}", lambda d, w=who: d.req("GET", f"/accounts/{s['root']}/users/{s['s1']}/edit", who=w)))
    return F

def showx(s):
    F = []
    for who in ("admin", "t", "s1", None):
        for tgt in ("s1", "s2", "t"):
            F.append((f"users#show {tgt} as {who}", lambda d, w=who, x=tgt: d.req("GET", f"/users/{s[x]}", who=w)))
    F.append(("users#show in account", lambda d: d.req("GET", f"/accounts/{s['root']}/users/{s['s2']}", who="admin")))
    return F

def dash(s):
    F = []
    for who in ("admin", "t", "s1", None):
        F.append((f"dashboard as {who}", lambda d, w=who: d.req("GET", "/", who=w)))
        F.append((f"become s1 as {who}", lambda d, w=who: d.req("GET", f"/?become_user_id={s['s1']}", who=w)))
        F.append((f"become bad as {who}", lambda d, w=who: d.req("GET", "/?become_user_id=999999", who=w)))
        F.append((f"as_user_id as {who}", lambda d, w=who: d.req("GET", f"/?as_user_id={s['s1']}", who=w)))
    return F

def grades(s):
    F = []
    for who in ("s1", "o", "t", "admin", "u", "s2", None):
        F.append((f"/users/s1/grades as {who}", lambda d, w=who: d.req("GET", f"/users/{s['s1']}/grades", who=w)))
        F.append((f"/grades?user_id=s1 as {who}", lambda d, w=who: d.req("GET", f"/grades?user_id={s['s1']}", who=w)))
    F.append(("/users/999999/grades as admin", lambda d: d.req("GET", "/users/999999/grades", who="admin")))
    F.append(("/grades?user_id=abc as o", lambda d: d.req("GET", "/grades?user_id=abc", who="o")))
    return F

def avatar(s):
    F = []
    for x in ("s1", "s2", "t"):
        for who in ("s1", None):
            F.append((f"avatar {x} as {who}", lambda d, x=x, w=who: d.req("GET", f"/images/users/{s[x]}", who=w)))
        F.append((f"api user {x}", lambda d, x=x: d.req("GET", f"/api/v1/users/{s[x]}?include[]=avatar_url", who="admin", accept=J)))
        F.append((f"api profile {x}", lambda d, x=x: d.req("GET", f"/api/v1/users/{s[x]}/profile", who="admin", accept=J)))
    for url in ("http://www.example.com/files/7/download", "https://ext.example.com/a.png#frag", "http://www.example.com/images/thumbnails/9~3/xyz?a=b"):
        F.append((f"update avatar {url}", lambda d, u=url: d.req("PUT", f"/api/v1/users/{s['s2']}", who="admin", accept=J,
                                                                 form={"user[avatar][url]": u})))
    return F

def bookmarks(s):
    F = []
    B = "/api/v1/users/self/bookmarks"
    for who in ("s1", "s2", None):
        F.append((f"index as {who}", lambda d, w=who: d.req("GET", B, who=w, accept=J)))
        F.append((f"show s1b as {who}", lambda d, w=who: d.req("GET", f"{B}/{s['s1b']}", who=w, accept=J)))
    F.append(("index paged", lambda d: d.req("GET", B + "?per_page=2&page=2", who="s1", accept=J)))
    F.append(("index slash", lambda d: d.req("GET", B + "/", who="s1", accept=J)))
    F.append(("show missing", lambda d: d.req("GET", f"{B}/999999", who="s1", accept=J)))
    F.append(("show abc", lambda d: d.req("GET", f"{B}/abc", who="s1", accept=J)))
    F.append(("create", lambda d: d.req("POST", B, who="s1", accept=J, form={"name": "New", "url": "/x", "data[k]": "v"})))
    F.append(("create json", lambda d: d.req("POST", B, who="s1", accept=J, json_body={"name": "J", "url": "/j", "data": {"a": [1, True, None, "<b>"]}})))
    F.append(("create at 1", lambda d: d.req("POST", B, who="s1", accept=J, form={"name": "First", "url": "/f", "position": "1"})))
    F.append(("create at abc", lambda d: d.req("POST", B, who="s1", accept=J, form={"name": "A", "url": "/a", "position": "abc"})))
    F.append(("create no name", lambda d: d.req("POST", B, who="s1", accept=J, form={"url": "/a"})))
    F.append(("create anon", lambda d: d.req("POST", B, accept=J, form={"name": "A", "url": "/a"})))
    F.append(("update", lambda d: d.req("PUT", f"{B}/{s['s1b']}", who="s1", accept=J, form={"name": "Renamed"})))
    F.append(("update move", lambda d: d.req("PUT", f"{B}/{s['s1b']}", who="s1", accept=J, form={"position": "3"})))
    F.append(("update data", lambda d: d.req("PUT", f"{B}/{s['s1b']}", who="s1", accept=J, json_body={"data": {"z": "y"}})))
    F.append(("update other's", lambda d: d.req("PUT", f"{B}/{s['s2b']}", who="s1", accept=J, form={"name": "X"})))
    F.append(("destroy", lambda d: [d.req("DELETE", f"{B}/{s['s1b']}", who="s1", accept=J), d.req("GET", B, who="s1", accept=J)]))
    F.append(("destroy other's", lambda d: d.req("DELETE", f"{B}/{s['s2b']}", who="s1", accept=J)))
    return F

def career(s):
    F = []
    P = "/api/v1/career/user_experiences"
    r2 = {"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}
    for who in ("cu_p", "dcu_p", "acu_p"):
        w = who[:-2]
        F.append((f"create as {w}", lambda d, w=w: d.req("POST", P, who=w, accept=J, headers=r2)))
        F.append((f"destroy as {w}", lambda d, w=w: d.req("DELETE", P, who=w, accept=J, headers=r2)))
        F.append((f"create destroy create as {w}", lambda d, w=w: [d.req(m, P, who=w, accept=J, headers=r2) for m in ("POST", "DELETE", "POST")]))
    F.append(("create non-career root", lambda d: d.req("POST", P, who="s1", accept=J)))
    F.append(("destroy non-career root", lambda d: d.req("DELETE", P, who="s1", accept=J)))
    F.append(("destroy anon", lambda d: d.req("DELETE", P, accept=J, headers=r2)))
    return F

SETS = {"show": show, "showx": showx, "dash": dash, "grades": grades, "avatar": avatar, "bookmarks": bookmarks, "career": career}


def cp20(s):
    """cp20: syllabus course home, the download button, remember-me logins."""
    F = [("syllabus home as t", lambda d: d.req("GET", f"/courses/{s['syl']}", who="t"))]
    for a in ("gone_a", "here_a"):
        F.append((f"assignment {a} as t", lambda d, a=a: d.req("GET", f"/courses/{s['dl']}/assignments/{s[a]}", who="t")))
    login = {"pseudonym_session[unique_id]": "sam@example.com", "pseudonym_session[password]": "password123",
             "pseudonym_session[remember_me]": "1"}

    # authlogic sets the remember-me cookie only over https
    H = {"X-Forwarded-Proto": "https"}

    def remembered(d):
        d.req("POST", "/login/canvas", form=login, headers=H)
        d.jar = {"pseudonym_credentials": d.jar["pseudonym_credentials"]}
        d.req("GET", "/", headers=H)
        d.req("GET", "/profile/settings", headers=H)

    def bad_token(d):
        d.req("GET", "/", headers={**H, "Cookie": "pseudonym_credentials=1::nope::nope"})

    def logout(d):
        d.req("POST", "/login/canvas", form=login, headers=H)
        creds = d.jar["pseudonym_credentials"]
        d.req("POST", "/logout", form={"_method": "delete"}, headers=H)
        d.req("GET", "/", headers={**H, "Cookie": "pseudonym_credentials=" + creds})
    F += [("remember-me login", remembered), ("remember-me bad token", bad_token), ("remember-me logout", logout)]
    return F
SETS["cp20"] = cp20
