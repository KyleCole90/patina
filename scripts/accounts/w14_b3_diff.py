#!/usr/bin/env python3
import os, re, sys; sys.path.insert(0, os.path.dirname(__file__))
import w14_lib
from w14_lib import S, req
a = S["account_id"]
out = []
for n, who, path in [("reports_tab admin", "admin", f"/accounts/{a}/reports_tab"),
                     ("reports_tab denver", "tz", f"/accounts/{a}/reports_tab"),
                     ("reports_tab sub (no history)", "admin", f"/accounts/{S['sub']}/reports_tab"),
                     ("reports_tab student", "stu", f"/accounts/{a}/reports_tab"),
                     ("api reports html", "admin", f"/api/v1/accounts/{a}/reports?include[]=description_html&include[]=parameters_html"),
                     ("api reports desc only", "admin", f"/api/v1/accounts/{a}/reports?include[]=description_html"),
                     ("api reports params_html ignored", "admin", f"/api/v1/accounts/{a}/reports?include[]=params_html"),
                     ("api reports sub html", "admin", f"/api/v1/accounts/{S['sub']}/reports?include[]=parameters_html"),
                     ("api reports student html", "stu", f"/api/v1/accounts/{a}/reports?include[]=description_html")]:
    r = req(who, path, accept="application/json") if path.startswith("/api/") else req(who, path)
    if isinstance(r[2], list):
        for rep in r[2]:
            lr = rep.get("last_run") if isinstance(rep, dict) else None
            if isinstance(lr, dict):
                for k in ("id", "started_at", "ended_at", "run_time", "file_url", "attachment"):
                    if k in lr: lr[k] = "X"
    out.append([n, r])
import json; print(json.dumps(out))
