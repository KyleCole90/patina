#!/usr/bin/env python3
"""Gate 1 for POST /courses/:id/copy with nested date_shift_options
(day_substitutions, as the course copy page posts it), shift and remove.
Twin courses (the copy writes a course and a content migration); compares
status and the migration's workflow state and settings (without\n`id_prepender`, which follows each twin's migration id) and hash classes.
Usage: http_diff.py SLOT"""
import json, os, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import RAILS, RUST, RC, setup, opener
HERE = os.path.dirname(os.path.abspath(__file__))

def post(base, ids, form):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["teacher"]),
         "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = opener.open(urllib.request.Request(f"{base}/courses/{ids['course']}/copy", data=form.encode(), headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, rust_served(r.headers)

def mig(ids):
    code = f'''cm = ContentMigration.where(source_course_id: {ids["course"]}).order(:id).last
puts JSON.generate(cm && [cm.workflow_state, cm.migration_settings.to_hash.except("source_course_id", "id_prepender").to_a.map {{ |k, v| [k, v.is_a?(Hash) ? v.to_a : v] }}, cm.migration_settings[:date_shift_options].class.name, cm.migration_settings.dig(:date_shift_options, :day_substitutions).class.name])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

ok = total = 0
for form in ("course[name]=Copy+Days&adjust_dates[enabled]=1&adjust_dates[operation]=shift_dates&date_shift_options[old_start_date]=Jul+1%2C+2012"
             "&date_shift_options[old_end_date]=Jul+11%2C+2012&date_shift_options[new_start_date]=Aug+5%2C+2012&date_shift_options[new_end_date]=Aug+15%2C+2012"
             "&date_shift_options[day_substitutions][1]=2&date_shift_options[day_substitutions][3]=4",
             "course[name]=Copy+Remove&adjust_dates[enabled]=1&adjust_dates[operation]=remove_dates"
             "&date_shift_options[old_start_date]=&date_shift_options[day_substitutions][1]=2"):
    a, b = setup(f"{HERE}/setup.rb"), setup(f"{HERE}/setup.rb")
    ra, rb = post(RAILS, a, form), post(RUST, b, form)
    ma, mb = mig(a), mig(b)
    good = ra[0] == rb[0] and ma == mb and rb[1]
    total += 1
    ok += good
    print(("same " if good else "DIFF ") + f"{form[12:40]} ({'rust' if rb[1] else 'fallback'}) status={ra[0]}")
    if not good:
        print("  rails", ra, json.dumps(ma)[:700], "\n  rust ", rb, json.dumps(mb)[:700])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
