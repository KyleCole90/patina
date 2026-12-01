# w16 route-coverage (slot 11)

## The list
`rust/oracle/route-coverage.tsv` (generator `rust/scripts/route-coverage/run.sh`, rerun per checkpoint with `PROXIED_DIR=`). Rails routes come from `Rails.application.routes`; Rust routes are read from every `.route(...)` in `crates/web/src` (`rust_routes.py`). The 14 cp15 unregistered paths owned by other w16 workers are excluded.

| tier | registered | param only | unregistered |
|---|---:|---:|---:|
| high | 879 | 31 | 618 |
| medium | 336 | 37 | 373 |
| low | 314 | 3 | 249 |

"param only" means Rust catches the path only through a parameter segment (for example `/login/otp` on `/login/{provider}`). `check_suite_hits` comes from `rust/oracle/traffic` (89k requests), because `cp15-rust/traffic` holds only the 269 proxied requests (that count is the `proxied_hits` column). Only 3 unregistered or param-only routes have check-suite traffic, so the rest of the 618 high-tier routes are invisible to the "zero proxied" number. The tier is a heuristic that uses the controller name. Account-scoped copies of course pages are medium.

## Ported
| route | commit | gate 1 | gate 2 | gate 3 |
|---|---|---|---|---|
| `GET /api/v1/courses/:id/course_pacing/:id` (`course_paces#api_show`) | see git log `pacing: port course_paces#api_show` | 23/23 identical (teacher, student 403, anon 401, cross-course, missing, disabled, string ids). progress rows the same | 7 course_paces selenium files: 97/97 rust, 97/97 external | 390/390 pacing requests served by Rust. Non-numeric id falls back, the same as update |

Negative control: with `authorize_course` removed, 8 student and anonymous cases return 200 instead of 403 or 401 (15/23).

## Left
Everything else in the high tier: 617 routes. Biggest controllers: files 83, rubric_assessments 36, courses 30, external_tools 25, conferences 25, folders 24, rubric_associations 23. Many are resource routes that Rails generates for actions that don't exist, so they never answer. Before porting them, filter the tsv to actions that are defined (`controller.action_methods`). Most high-tier controllers are owned by other w16 workers (files, users, courses, discussions, media, conferences, LTI). Unowned candidates: rubric associations/assessments API writes, section and student-enrollment pace APIs, `modules/:id/date_details` (in `assignments/date_details.rs`, so coordinate with assignments-checkpoints).

## Cost
Rust lines added: ~50 (pacing.rs). Shared-layer changes: none. Slowed by release builds (~15 min each) and the commit queue.
