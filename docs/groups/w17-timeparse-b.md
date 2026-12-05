# w17 timeparse-b (slot 14)

2026-12-04/05. Log: /scratch/wave17-leftovers/timeparse-b/LOG.md.

**Zone `Fallback(` sites** (regex
`Fallback\("[^"]*([Tt]ime[ _.]?[Zz]one|UTC|\btz\b|non-iso|timestamp parse|Time\.zone)`
in rust/crates): 114 at `1749c3fef0a`, 116 at `694604f1b29` (the base of the code
commit), and 98 after. All `Fallback(` sites: 7884 → 7868 at `694604f1b29`.

The count understates the change. Pages that still print UTC now refuse through one
helper, `Shell::utc_only` / `time_parse::utc_course_only`, which has 17 call sites
and a single `Fallback(` string. Before, every HTML page refused any non-UTC
`Time.zone` through the layout guards.

## What changed
| Commit | What |
|---|---|
| `f01b1205b70` | Error reports: `session_id` comes from the `log_session_id` cookie, as Rails' `RequestContext::Generator` does. With no cookie it is nil, where Rust used to write the session's id. |
| `a9e72856881` | The time zone work. Details below. |
| `241b1b6febb` | Gate scripts. `timeparse/seed_w17.rb` and the `w17` set in `cases.py` (writes in Denver/Auckland/UTC users × UTC/NY/Denver courses). `page-tools` `PT_TZ=1` fixture (zoned users, courses, sub-account). AGS all-day cases. `timeparse/gate2.sh`. `diff.py` re-reads Rails' address after the seed restarts the container. |

What `a9e72856881` covers:
- **Layout.** The 7 shell/context guards are gone. `Shell.time_zone` is `set_time_zone`: the user's known zone, else the domain root's `default_time_zone`.
  - `ContextEnv.time_zone` (`CONTEXT_TIMEZONE`) is `Course#time_zone`, `Account#default_time_zone`, or the group's context zone. On the user files page it is `User#time_zone`.
  - Each context runs `preflight_zone`, so a missing `timezone/*.js` is a fallback before any write.
  - page.env times are written with the `Time.zone` offset (`localize_all_times`).
- **Pages that now print in the zone:**
  - course settings (zone select, start/end inputs, sections tab);
  - account settings;
  - profile settings;
  - profile/communication weekly range (checked against a 32-row Rails table: 4 buckets × 4 user zones × 2 `Time.zone`s);
  - speedgrader;
  - import page and course copy;
  - group upcoming events.
- **Pages that still refuse** (`utc_only`):
  - users#show, roster user, self enroll, terms, sections;
  - grade summary, eportfolio, collaborations;
  - module item pages;
  - the quiz pages;
  - quiz edit, when the quiz has a lock explanation.
- **Writes:**
  - Overrides create/update/batch/destroy: `Time.zone.parse`, fancy midnight and all-day in the request zone. Versions record TWZ YAML with nanosecond fancy midnight.
  - Date details for an assignment or a page.
  - Web `assignments#create`.
  - AGS line item create (`infer_all_day` in the root's zone).
  - Gradebook CSV filename.
  - GraphQL `CreateDiscussionTopic`: dates printed in the zone, and the stream item in TWZ form. Still falls back for a graded topic or a file in a non-UTC zone.
- **AGS reads:** line items print `startDateTime`/`endDateTime` in `Time.zone`, and so does the stale score message (`iso8601(3)`).
- **Exposed once the guards went** (these pages were proxied before):
  - Quiz show no longer adds `padless-content`. Rails sets `@padless` after `render`, which in test mode is too late.
  - Quiz show prints an empty `data-submitted-count` for users who can't grade, where Rust printed 0.

## Gates (gate build `l11` on `694604f1b29` + the diff)
- **Gate 1, timeparse `w17`:** 162 of 322 identical. 271 served by Rust, 51 proxied.
  - Against each case's UTC control (`zonecmp.py`), 46 zone diffs remain. All also appear in the l6/l8 runs, and none is new. They are:
    - page version key order and anchors;
    - the GraphQL create `[]` row form;
    - the gradebook CSV random uuid;
    - GraphQL student cases with no control: Rails writes the TWZ stream form even for a UTC student.
  - The error report cases are identical, including the `session_id` column.
- **AGS (lti-tail2 `ags`),** `Account.default` in UTC and in Pacific/Auckland: 20 of 36 identical in each, with the same diffs.
  - The remaining diffs are the harness masking small ids after gate 1's reseed (`courses/4` vs `courses/5`).
  - Before the AGS read fix, Auckland had 2 diffs that UTC didn't: `endDateTime` and the stale score message.
- **Page tools:**
  - PT_TZ=1 TOOLS=0: 826/826.
  - PT_TZ=1 TOOLS=1: 823/826.
  - PT_TZ=0 TOOLS=0: 823/826.
  - Every remaining diff is a creation time one minute apart, mostly on pages Rails served for both sides.
  - The profile/communication weekly range can still differ by 1h or 6h between runs, because page-tools seeds a separate root account and users for each side, and the bucket is `(shard + login account) % 4` and `user id % 360`.
- **Gate 2** (`timeparse/gate2.sh`, check-suite ids, rust mode 0 failures each):
  - assignment_overrides_api 89, assignment_edit 44, discussions_new_page 59;
  - course_settings 54, course_sections 19;
  - profile 51, profile_communications 8, localized-timezone-lists 1;
  - self_enrollment 20, gradebook_uploads 28, assignments 118.
  - External mode had 1 failure each in course_settings and course_sections, and none in rust mode.
- **Gate 4** (gate 1 with `request_zone` forced to UTC, own target dir): 123 zone diffs against 46. The gate catches the change.
- `write-safety/check.py`: 0 fallbacks after a write.

## Left
- **`utc_only` pages (17 call sites):** users#show, roster user, self enroll, terms, sections, grade summary, eportfolio, collaborations, module item pages, quiz show/take/history/question banks.
  - Each prints server-side times that need `Time.zone` formatting: enrollment dates, lock explanations, quiz dates.
  - `lock_explanation` in the API serializers still formats UTC.
- **Remaining fallbacks:**
  - Calendar broadcast (6) and calendar web parse (3).
  - The `non-ISO timestamp parse` sites (7).
  - quizzes_api date-only and publish updates; quizzes#new.
  - `assignments#show` user/course zone; the GraphQL user/course zone guards.
  - `CreateDiscussionTopic` graded or with a file; learning_object_dates discussion update.
  - Profile settings access tokens; users model_json; remove_user json.
- **Known Rails differences not fixed:**
  - Web `assignments#create` writes no version row where Rails writes one.
  - API override versions keep the microsecond fancy midnight.
  - Version YAML key order on page versions.
- The page-tools per-side fixture makes the weekly range useless as a cross-server check. A shared-account fixture would fix that.
