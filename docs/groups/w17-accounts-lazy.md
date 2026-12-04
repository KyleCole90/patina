# w17 accounts-lazy

Slot 6. 2026-12-04. Log: /scratch/wave17-leftovers/accounts-lazy/LOG.md.

## What changed
- `1bf7798ca35` shared: `Account.default` is created as Rails creates it.
  - `web/src/site_admin.rs` gains `default_account`/`default_id`/`default_at`
    beside the Site Admin helpers, both over one `special_at`. Test mode
    creates the account. Production keeps one named fallback
    (`Account.default nil in production`), because Rails gets nil there.
  - Rails' `load_account` asks `HostUrl.is_file_host?` whenever
    `request.host_with_port != HostUrl.default_host`. That reads
    `Account.default` and creates it on every request, even when the
    harness names the domain root account. `Ctx::from_parts` now does the
    same in test mode, right after the Site Admin.
- `f4fca2205b8` flags: `Target::existing` covers a context row the handler
  already read. Courses and accounts are soft-deleted, and their account ids
  are foreign keys, so the row can only be missing after a hard delete
  mid-request. That case gets `RowNotFound`, as `Target::account` already
  did.
- `4c909c155c7` shell: `text_editor_preference` is a known preference.
  Only block-editor wiki pages read it, so a user who set it no longer
  falls back on every page.
- `9ffa14f450e` scripts: `rust/scripts/accounts-lazy/` holds the gate 1
  seed, runner and diff, with 59 cases.
- `4f2b0863727` areas, 58 files (rebased once onto a newer HEAD; cargo check passed):
  - The `api_find` ids "default" and "site_admin" (accounts API, features,
    dev keys, auth providers, SIS, outcomes, LTI services and others) now
    create the account through `crate::site_admin`.
  - Flag target loads of rows the handler already read use
    `Target::existing`. The codemod is
    /scratch/wave17-leftovers/accounts-lazy/flag_codemod.py. 7 sites were
    edited by hand.
  - Flag query errors map through `raised::db_err`, so a Postgres error
    returns Rails' 500.

Counts for the brief's family grep:

| Family | Before | After |
|---|---|---|
| flag target | 106 | 0 |
| Account.default | 16 | 1 (the new production-only fallback) |
| site_admin creation | 12 | 0 |
| feature flag query | 8 | 0 |
| root account setting | 8 | 8 |
| block_editor | 9 | 9 |
| **Total** | **159** | **18** |

`Fallback(` across rust/crates: 8702 → 8555 at the gated base. At the
rebased HEAD, 8423 → 8276.

## Gates
- **Gate 1** (`rust/scripts/accounts-lazy/run.sh`, slot 6, release build):
  - The seed has no Default Account and no `default_account_id` setting.
    It has a Site Admin admin, a root admin, teacher, student and
    outsider, and a block_editor sub-account with course and group pages.
  - The 59 cases include outsider and logged-out cases. Each side restores
    the seed, then the script dumps every public table.
  - 54 of 59 are identical, and Default Account rows match in all 59. The 5
    other diffs are pre-existing and not from this change:
    - ENV key order on assignment edit and account settings
    - quiz edit `SECTION_LIST`
    - modules markup
    - the block-editor page API's `asset_user_accesses` (Rails writes it,
      Rust does not)
- **Gate 2**, both modes:
  - These spec files pass the same way in both modes:
    - feature_flags_api 17
    - accounts_api 194
    - developer_keys 13
    - authentication_providers_api 55
    - sis_imports_api 45
    - outcome_groups_api 98
    - conversations_api 117
    - selenium course_wiki_page_teacher 10
    - discussions_index_page_teacher_v2 29
    - groups_pages_teacher 43
    - selenium assignments
    - account_admin_developer_keys 24
  - These fail only in Rust mode, and also fail on the baseline binary
    (w17-rows-locale), so they are not from this change:
    - accounts_api:426 (global_id)
    - developer_keys, 6 failures (global_id)
    - account_admin_developer_keys, 10 failures
- **Gate 4**: a release musl build in its own target dir. As a mutation
  check, that binary had the host-conditioned creation disabled. Gate 1
  then fell to 35 of 59, with 24 `default_rows=1/0`, so gate 1 detects
  the Ctx creation.
- write-safety check.py: 0.

## What is left, and why
- **root account setting (8).** Each one needs a feature, not a guard:
  - `dashboard_url` overrides the dashboard_url helper in every
    controller's redirects.
  - `horizon_account_ids` is context-specific Career routing.
  - Unusual `help_link_name`, `help_link_icon` and `avatars` values only
    arrive through raw API input. An unknown icon renders an arbitrary svg
    partial or raises a 500 in Rails.
- **block_editor (9).** The feature has `state: disabled` in
  `config/feature_flags/rich_content_experience_release_flags.yml`. Rails
  registers it as `DISABLED_FEATURE`, which applies to no context, so
  `enable_feature!` fails. Neither server can reach these sites. A port was
  written and then reverted because it can't be gated.
