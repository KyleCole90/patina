# w16 modules-a

Slot 6, 2026-12-03. Log: /scratch/wave16-leftovers/modules-a/LOG.md.

**`Fallback(` lines in routes/modules (+ modules.rs): 391 before (c5f1a63fe3e), 372 after.**

## What changed
- `58fb362203d` (shared, visibility only): `graphql::raised` and `pacing::enqueue_course_pace_publish` are `pub(crate)`.
- `d9acf0ca5a1` modules:
  - `ContentTag#update_course_pace_module_items` ported (`modules/course_paces.rs`, `db/module_course_paces.rs`).
    After each tag save, each published pace gets its `course_pace_module_items` row (added, or removed when the
    item isn't assignable or is deleted) and a `course_pace_publish` Progress plus job, by Rails' rules.
    Reorder republishes every published pace (`ContextModulesController#reorder`).
  - Module create, update and reorder, item create, update and update_item, remove_item, item destroy and module
    destroy now serve paced courses: 16 sites → 6.
  - The 6 that stay are narrowed to cases where more tags or assets get saved: publish, module move, submittable
    rename, batch publish, duplicates. They fall back only when the course has a published pace.
  - One new site, before the first write: deleting an item whose assignment has overrides (`destroy_all` isn't ported).
  - 9 `db tx` failures answer Rails' 500 (`Fallback::after_write`); the flag lookups use `raised::db_err`.
  - `find_course` uses `api::find::course_id` (sis ids, non-numeric ids give 404).

## Gates
- Gate 1 (`scripts/modules-a/run.sh paces`, slot 6, HTTP + full DB rows, teacher/student/logged-out): 21/34.
  - The pace tables (`course_pace_module_items`, `progresses`, `delayed_jobs`) are identical in every case.
  - The other 13 diffs also show on the same seed with paces off (`PACES=0`, 19/34). Those handlers already ran in
    Rust, so the diffs come from existing gaps, not this change. They are:
    - web XHR responses send `cache-control: no-store`;
    - `courses` and `assignment_groups` `updated_at` touches;
    - a missing `versions` row on an assignment rename;
    - reorder JSON key order.
- Gate 2 (`scripts/modules/gate2_check_suite.sh`, release binary): 14 files, 372 examples, 0 failures in
  external and rust modes.
- Gate 4 (`/scratch/cargo/w16-modules-a-neg`, with republish turned off): 15/34. The 13 paced write cases lose
  their progress and job rows.
- write-safety check.py: 0.

## Left, and why
- About 370 sites, most of them single-reason. These were not reached in this run.
- Roughly 40 are `... yaml` decode failures. To serve them, Rust would have to show that its YAML decoder accepts
  everything Psych does, or that Rails fails the same way.
- Item-not-found 404s on the web item routes need the shared 404 page from a `Call` handler. `not_found_page`
  takes a page `Req`.
- The locale reasons belong to the i18n owners.
- In production (outside test mode), pace jobs get `delayed_jobs` ids after the SLM and downstream jobs. Rails
  enqueues them before those jobs.
