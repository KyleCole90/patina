"""Gate 1 cases for wave 22 lti-tools. Every case with a write or an
ErrorReport is a write case (full DB diff)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "fixups_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "fixups", "cases.py"))
_fx = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_fx)
Case, HTML = _fx.Case, _fx.HTML


def devkeys_cases(s):
    k, k2, k3, d, r = s["key"], s["key2"], s["key3"], s["default_key"], s["root"]
    u = lambda i: f"/api/v1/developer_keys/{i}"
    b = lambda i: f"/api/v1/accounts/{r}/developer_keys/{i}/developer_key_account_bindings"
    W = dict(write=True)
    return [
        Case("update event bogus", u(k), "admin", "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("update event activate on active", u(k), "admin", "PUT", form={"developer_key[event]": "activate"}, **W),
        Case("update event number", u(k), "admin", "PUT", json_body={"developer_key": {"event": 5}}, **W),
        Case("update event null", u(k), "admin", "PUT", json_body={"developer_key": {"event": None}}, **W),
        Case("update event list", u(k), "admin", "PUT", json_body={"developer_key": {"event": ["a"]}}, **W),
        Case("update developer_key string", u(k), "admin", "PUT", form={"developer_key": "abc"}, **W),
        Case("update developer_key missing", u(k), "admin", "PUT", form={"x": "1"}, **W),
        Case("update developer_key null", u(k), "admin", "PUT", json_body={"developer_key": None}, **W),
        Case("update scopes removed tokens", u(k), "admin", "PUT",
             json_body={"developer_key": {"scopes": ["url:GET|/api/v1/courses"]}}, **W),
        Case("update scopes removed nameless key", u(k3), "admin", "PUT",
             json_body={"developer_key": {"scopes": []}}, **W),
        Case("update scopes kept", u(k), "admin", "PUT",
             json_body={"developer_key": {"scopes": ["url:GET|/api/v1/courses", "url:GET|/api/v1/users/:id"], "name": "N2"}}, **W),
        Case("update deactivate default", u(d), "sa", "PUT", json_body={"developer_key": {"event": "deactivate"}}, **W),
        Case("update deactivate + bad uri", u(k), "admin", "PUT",
             json_body={"developer_key": {"event": "deactivate", "redirect_uris": ["not a uri"]}}, **W),
        Case("update activate + bad scope", u(k2), "admin", "PUT",
             json_body={"developer_key": {"event": "activate", "scopes": ["bogus"]}}, **W),
        Case("update name true, list name dropped", u(k), "admin", "PUT",
             json_body={"developer_key": {"name": True, "notes": ["x"], "email": {"a": 1}, "scopes": "str"}}, **W),
        Case("update name false", u(k), "admin", "PUT", json_body={"developer_key": {"name": False}}, **W),
        Case("update scopes null dropped", u(k), "admin", "PUT", json_body={"developer_key": {"scopes": None, "notes": "n"}}, **W),
        Case("update redirect_uris nested list dropped", u(k), "admin", "PUT",
             json_body={"developer_key": {"redirect_uris": [["http://a.com"]], "notes": "n"}}, **W),
        Case("update teacher", u(k), "teacher", "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("update logged out", u(k), None, "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("destroy default", u(d), "sa", "DELETE", **W),
        Case("destroy teacher", u(k), "teacher", "DELETE", **W),
        Case("create developer_key string", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             form={"developer_key": "abc"}, **W),
        Case("create developer_key true", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": True}, **W),
        Case("create developer_key false", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": False}, **W),
        Case("create developer_key blank", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             form={"developer_key": " "}, **W),
        Case("create developer_key list", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": ["a"]}, **W),
        Case("create name list dropped", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": {"name": ["a"], "notes": "x"}}, **W),
        Case("create student", f"/api/v1/accounts/{r}/developer_keys", "s1", "POST",
             form={"developer_key": "abc"}, **W),
        Case("bind default off", b(d), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "off"}, **W),
        Case("bind default on", b(d), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "on"}, **W),
        Case("bind bogus", b(k), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "bogus"}, **W),
        Case("bind deleted", b(k), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "deleted"}, **W),
        Case("bind teacher", b(k), "teacher", "POST",
             form={"developer_key_account_binding[workflow_state]": "deleted"}, **W),
    ]


def tii_cases(s):
    r, sub, sub2 = s["root"], s["sub"], s["sub2"]
    base = lambda a: f"/api/v1/accounts/{a}/asset_processors/tii_migrations"
    W = dict(write=True)
    return [
        Case("tii index admin", base(r), "admin"),
        Case("tii index sub account", base(sub), "admin"),
        Case("tii index teacher", base(r), "teacher"),
        Case("tii index logged out", base(r), None),
        Case("tii index sub admin on root", base(r), "sub2_admin"),
        Case("tii create sub2", base(sub2), "admin", "POST", form={"email": "a@b.c"}, **W),
        Case("tii create sub2 no email", base(sub2), "sub2_admin", "POST", **W),
        Case("tii create root", base(r), "admin", "POST", json_body={"email": ["x"]}, **W),
        Case("tii create teacher", base(sub2), "teacher", "POST", **W),
        Case("tii migrate_all", base(r) + "/migrate_all", "admin", "POST", form={"email": "a@b.c"}, **W),
        Case("tii migrate_all no email", base(r) + "/migrate_all", "admin", "POST", **W),
        Case("tii migrate_all sub", base(sub) + "/migrate_all", "admin", "POST", **W),
        Case("tii migrate_all student", base(r) + "/migrate_all", "s1", "POST", **W),
    ]


def tii_off_cases(s):
    r = s["root"]
    base = f"/api/v1/accounts/{r}/asset_processors/tii_migrations"
    return [
        Case("tii off index", base, "admin", write=True),
        Case("tii off create", base, "admin", "POST", write=True),
    ]


def domain_cases(s):
    u = f"/api/v1/accounts/{s['root']}/lti_registrations/check_domain_duplicates"
    return [
        Case("domain list", u + "?domain[]=x.example.com", "admin", write=True),
        Case("domain empty list", u + "?domain[]=", "admin", write=True),
        Case("domain hash", u + "?domain[a]=x.example.com", "admin", write=True),
        Case("domain json false", u, "admin", "GET", json_body={"domain": False}, write=True),
        Case("domain json true", u, "admin", "GET", json_body={"domain": True}, write=True),
        Case("domain json int", u, "admin", "GET", json_body={"domain": 5}, write=True),
        Case("domain json empty list", u, "admin", "GET", json_body={"domain": []}, write=True),
        Case("domain teacher", u + "?domain[]=x", "teacher", write=True),
        Case("domain logged out", u + "?domain[]=x", None, write=True),
    ]


SETS = {"domain": domain_cases, "devkeys": devkeys_cases, "tii": tii_cases, "tii_off": tii_off_cases}
