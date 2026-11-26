# Wave 8: files-smalls (slot 14)

Start 2026-11-26 10:31 UTC, end about 11:35 UTC.

## Done
- `POST /api/v1/courses/:id/files` (`courses#create_file`, 39 cp7
  requests) and `POST /api/v1/users/:id/files` (`users#create_file`,
  `self` only, 28): 241e0c8230b. Both run the Attachment `:create`
  check (`manage_files_add` on the context), then the shared
  `file_store::preflight` with `check_quota`. The new attachment's
  `root_account_id` is the domain root (`Attachment.current_root_account`).
  - Named fallbacks: `users#create_file other user` (Rails authorizes on
    `@user` but uploads into `@current_user`), `create_file without a file
    name` (Rails 500s), `create_file limited access for students` (domain
    root has `allow_limited_access_for_students`; Rails runs
    `check_limited_access_for_students`). `upload via url` stays in the
    shared preflight.

## Gates
1. `SLOT=14 rust/scripts/files-smalls/http_diff.sh`: 13 of 13 identical
   (5 import-page cases from wave 7, 8 preflight cases incl. refused
   student 403, anonymous 401, missing course 404). Allowed difference,
   normalized in the script: attachment id (sequence not rolled back by the
   reset) and local root `./tmp` vs `tmp` in `upload_params.key`, with the
   Policy/Signature derived from it.
2. `both-modes.sh --only "external rust"` on
   `courses_api_spec.rb:5233` (32) and `users_api_spec.rb:3018` (30):
   3 failures each in both modes, the same ids (s3-storage examples, fail on
   Rails too). The first rust run had a 4th failure (user local upload url
   had a verifier because root_account_id was 0); fixed before commit.
3. Rust log for these routes across gates: 45 `served="rust"`, 25 proxied
   (20 `upload via url`, 2 other user, 2 limited access, 1 no name).

## Security
- Authorization runs before any write; refused users get Rails' 403/401
  bodies and no-cache headers. Uploads to another user's files never run
  in Rust.

## Not started (largest first)
`media_attachments_iframe` (54), `groups/:id/files` (42+, needs a group
page shell), `file_preview` (23; needs `context_module_action`,
`log_asset_access`, canvadoc/Google Docs checks, 4 templates),
collaborations (45), conferences (44+17), eportfolio (26).

## Cost
About 100 Rust lines in `routes/files.rs`; no shared-layer changes, no new
dependencies. Shared tree did not compile (others' edits); built from a
private worktree. No leftovers.
