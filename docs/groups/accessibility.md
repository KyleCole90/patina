# accessibility: port report

Ported (3 of 8): `accessibility/course_scan#show`, `issue_summary#show` and `resource_scan#index`, with the filters, sorts and pagination the frontend sends. Course `:read`/`:update` go through crate policy. Dates, workflow-state filters, syllabus and attachment scans, and pages past the end go to Rails with a named reason.

Fallback (5 of 8, whole action):
- `accessibility#index`: a course page, and the course shell (course tabs, ENV) isn't ported.
- `course_scan#create`: enqueues an inst-jobs n_strand plus singleton job (handler YAML, `source`, the lifecycle callbacks). That needs a shared job-enqueue layer, not group code.
- `preview#show`, `preview#create`, `accessibility_issues#update` (the frontend always sends `resolved`): these run the Nokogiri rule engine and `HtmlFixer`.

## Gates
1. HTTP parity (`rust/scripts/accessibility/http_setup.rb`, `http_diff.py`): **724 of 724 identical**, comparing status, content-type, Link, cache headers and body bytes. 312 of them were served by Rust, and every Rust ETag gives a 304. There are no allowed differences. Two found and fixed: `head :not_found` carries `application/json`, and the `group(:rule_type)` order changed once Rust used prepared statements, so these queries now run unprepared like Rails.
2. Check suite, 8 files, 131 examples: **external 131/131, rust 131/131**. No example fails in either mode.
3. Served by Rust during gate 2: course_scan GET 219, issue_summary 144, resource_scan 117, with **0 fallbacks** on ported routes. Proxied (unported): index 115, course_scan POST 106, preview GET 101, preview POST 89, issues PATCH 30. Count script: `rust/scripts/accessibility/served.sh`.
4. Negative control: `scan_json` dropped every active issue. Rust mode on `course_scan_spec.rb` gave 3 failures: "displays problem area in wizard", "shows issue counter in header", "shows next issue when skip button is clicked". Reverted, and the committed code never had the break.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T12:50:17Z to 14:03Z (about 73 min; about 35 of it was selenium runs) |
| Ruby lines covered (route-groups.md) | 922 for the group; the ported reads are about 330 of them |
| Rust lines added | 818 (db 269, routes 437, generated rule table 110, shared 2) plus 226 script lines |
| Commits | 0edbea27780 (shared), 88a58570053 (register), 097f3deb514 (port), this report |
| Shared-layer changes | `page::english_only` made `pub(crate)` (0edbea27780), because JSON routes run `set_locale` too |
| New deps | none |

Blockers:
- Other workers' uncommitted edits and a registered-but-uncommitted module (`grading_config_rows`) broke the shared tree's build. I built from a detached worktree with stub modules instead.
- `rust-test-server.sh` can't overwrite a running binary (text file busy).
- A killed wait loop of mine took down the first gate runner. I reran the last 3 files.
- No shared Features adapter for policy exists in `web`, so this group carries one (`AskedFlags`). It loads flags on demand and reruns the rules until they settle. It should move to a shared layer.
