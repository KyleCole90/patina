# Wave 22: grading, modules, rubrics (slot 7)

Paths: `routes/{submissions,gradebook,grading_config,grading_content,speedgrader,modules,pacing,outcomes_rubrics}*`, `db/src/submissions_grading*`. Base `e132e0b48a8`.

| Metric | Before | After |
|---|---:|---:|
| Proxied in area (check suite) | 0 | 0 |
| Unregistered routes | 0 | 0 |
| `Fallback(` in area | 198 | 180 |

## Ported
- Observer grade alerts (`Submission#create_alert`) inside module actions: new `db/src/observer_grade_alerts.rs`, collected via `module_events`.
- Modules: item create from deleted or graded content (`submittable`), front page rename, global announcements on index/progressions, `MODULE_FILE_DETAILS` usage_rights.
- Outcomes/rubrics: live assessment `RecordInvalid` 422s, outcome result redirects, account outcomes tab redirect, ghost outcome owners (Rails 500), `account_chain` root groups, RQD `hide_points` for `style=full`, audited rubric destroy events.
- Shared (backwards-compatible): `Page.raw_env_paths`, so nested ids stay numbers like `raw_env_keys` does.

## Gates
- Gate 1 (`rust/scripts/w22-grading`, HTTP + full DB row diff, logged-out and unauthorized cases): or 74/84, mod 28/30. Every diff exists at HEAD: legacy rubric HTML whitespace, user rubric 401/500 pages, classic modules index markup, rubric create `versions`/YAML key order/timestamps.
- Gate 2: 13 spec files (970 examples: module items/modules/live assessments/outcome groups/outcomes/outcome results/rubrics/observer alerts/submissions API + 4 selenium), 0 failures in external and rust modes.
- Gate 3: 9,414 requests `served="rust"`, 0 proxied, 0 500s.
- Gate 4: `live_assessments` passed-message mutation flipped 5 of 9 `la results` cases.

## Left (180), by cause
- `submissions_grading.rs` (35): quiz submission versions/grading, notifications, turnitin/tool submit, plus no-collector paths owned by assignments (unmute) and lti-tools (AGS scores, grade passback prechecks).
- Legacy rubric HTML (15): assets, cross-context, non-English locales, user rubrics; this needs the whitespace parity fix first.
- Outcome results (12) and outcomes_service/new-quiz alignments; rubric association writes (10): cross-course clone, points update, uniqueness. Audited rubric create/update need the `versions` row and YAML order that rubric create lacks.
- Modules (~45): lock redirects, duplicate content, graded wiki page content details, course home usage rights.

## Cost
| Start (UTC) | End (UTC) | Rust lines | Commits |
|---|---|---|---|
| 2026-12-11T10:23Z | 2026-12-11T23:20Z | +1,277 / -137 (incl. 882 new: alerts db + gate kit) | `a837eac483a`, `15741eef039` |

Slowed by: 27-minute canvas_web rebuilds and a ~2.5h commit lock queue (both requests outlived my `timeout 7000`; the sweep kept them).
