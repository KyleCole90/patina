# w17 ids-a

Slot 3. 2026-12-04. Log: /scratch/wave17-leftovers/ids-a/LOG.md.

**Family `Fallback\("[^"]*(non-numeric|api_find|multi-shard|shard|global id|~)`:
304 -> 80 (8b1f057aa82 -> 65cfc7e280d; 301 at the wave's start). All
`Fallback(` in rust/crates: 8231 -> 8080 (8692 at the wave's start).**

## Rails, probed (probe.rb, probe2.rb on slot 3, one shard)
- `find` / `find_by(id:)` is Switchman's `integral_id_for`: only `/\A-?\d+\Z/`
  or `/\A(\d+)~(-?\d+)\Z/`. `12abc`, ` 12`, `+12`, `12.7` are RecordNotFound;
  `0~12` and `12\n` are 12; `1~12` is the whole id (no row); past i64 is a
  RangeError 500.
- `where(id:)` tries the same forms, then ActiveModel's cast: `raw.to_i` when it
  starts with whitespace, a sign and a digit (`12abc`, ` 12`, `1_2` are 12).
  Past i64 matches nothing. `abc` binds NULL.
- `api_find` (w16 `api::find`): only digits, plus SIS/uuid/`self`.
- For `abc`, `-1`, `~5`, every reading finds no row.

## What changed (commits)
- shared `api::find`: `find_id`, `where_id`, `no_row`/`NO_ROW`, unit-tested
  against the probe.
- Four area commits: accounts/auth/users/sis_jobs; quizzes/outcomes/grading/
  a11y; courses/assignments/modules/pacing/...; graphql/lti/inbox/groups. Each
  site reads the id the way its Rails action does (api_find, find, where,
  to_i) and answers Rails' 404/401 in Rails' order. GraphQL ids follow
  `IDLoader` (`graphql/helpers.rs` `loader_id`, `legacy_node_id`).
- Shared route helpers: 15 route-local parse helpers (`parse_id`,
  `parse_local_id`, `local_id` in assignments, calendar, dashboard,
  eportfolios, migrations, polls_ai, submissions, enrollments, outcomes,
  users, groups_collab, lti, pages/html, dev_keys) return `NO_ROW` when no
  reading finds a row, so `abc` is answered like a missing numeric id.
- Harness `rust/scripts/ids-a` (sets A-E, on shard-lookups' seed).
- `context_pages/undelete.rs`: the assignment_group arm starts with
  `// write-safety-reset:`; only the group_category arm writes, so its
  pre-write checks forward to Rails again instead of a 500.

SHAs: 6d446878aed (api::find), 9052d2fb213 (accounts/auth/users/sis_jobs),
ecdb93eb229 (quizzes/outcomes/grading/a11y), 6565948713f (courses/...),
ec252d02143 (graphql/lti/inbox/groups), 65cfc7e280d (shared helpers).

## Gates (release build, slot 3)
- Gate 1 (each set: authorized, refused, logged out; writes with full DB diff),
  on the landed tree (65cfc7e280d): E 288/288, A 551/562, B 1378/1429,
  C 975/975, D 952/953 (same on d84f7cb183d plus this work, D 949). The rest:
  - A: `/about/ 3` (Rails differs from itself); password hash salt (rule 3);
    sis_import create writes `attachments.position` 1 vs Rails NULL for every
    term form, including plain ids (pre-existing, create path); sub-account
    create with `4abc`/` 4` parents now goes to Rails (Rust's create misses
    `stuck_sis_fields` and the cache job: pre-existing for plain ids).
  - B: quiz pages (show, edit, moderate, read_only, history, versions,
    managed_quiz_data), question bank, rubric and outcome pages (user outcomes: flag env nulls) differ for
    the plain numeric id exactly as for `0~3`/`003`: pre-existing page gaps.
    Gradebook `load_course` served logged-out calls on found courses (200
    where Rails says 401/403, plain ids too); it now goes to Rails logged out.
  - D: account group show (Rails differs from itself). GetUserCourses
    favorite groups order (Rails has no ORDER BY) differed before the last
    rebase only.
- Gate 2 (check-suite ids, external vs rust, 65 spec files picked per touched
  file from the oracle traffic; files that errored in both modes during the
  /tmp inode outage were rerun): 3770 examples, external 5 failures, rust 9.
  Both modes: calendar2_month 1, course_modules2_selective_release 2.
  Rust only: module_selective_release_item_assign_to :966/:727 and
  gradebook_grade_detail (3, then 4 on the last binary, different examples
  each run: `.slick-row` cell not found, known since w10); each passed twice
  when rerun alone. sections, grading_standards and custom_gradebook_column(s)
  API specs pass in both modes on the last binary.
- Gate 4 (`/scratch/cargo/w17-ids-a-g4`, `find_id` stops reading `0~n`):
  set B `0~` cases drop from 114/136 to 88/136 (quiz, grading period and
  standard lookups 404 where Rails finds the row).
- write-safety check.py (now follows calls): HEAD 692, this tree 693. Every
  finding at a touched site is on HEAD too: the "write" is `page::serve`'s
  badge-count write; one old line split in two.

## Left, and why
- multi-shard environment (12) and the other `multi-shard`/`across shards`/
  jobs2 shard checks: Rust has one DB pool (`db::shards`), so it can't serve a
  sharded install at all; a second Switchman shard on the slot would only
  exercise code Rust doesn't have. These guards stay until Rust routes queries
  per shard, which is a project of its own, not an id fix.
- `12abc`/` 12`/`0~12` forms behind the shared helpers: the readings
  disagree, so each caller needs its own split (find vs where vs api_find).
  ~800 call sites; `abc` forms are done.
- Non-id values matched by the grep (points_possible, weight, scaling factor,
  mastery score, AGS score/scoreMaximum, rubric points, nickname keys, limit).
- Sites whose 404/401 page Rust can't render identically yet keep their
  fallback for odd forms (question bank 404 flags, roster user mobile header,
  usage JSON 404, terms page, `/about/self`, rate_limiting 401 headers, group
  pages that echo the raw id). `api_find id past i64` (RangeError 500).
- Seen, not mine: sis_import create `attachments.position`; sub-account create
  `stuck_sis_fields`/job.
