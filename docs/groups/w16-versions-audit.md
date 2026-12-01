# Wave 16: versions-audit (slot 9)

2026-12-01 04:40 UTC to 12:03 UTC. Parity fixtures: `rust/scripts/audit/w16/run.sh <target>` (twin courses, Rails vs Rust, then `verify.rb` compares the DB). Pipe its output (`| cat > file`): `verify`'s `tee /dev/stderr` truncates a redirected file.

## Commits
- `7458847ebc3` smart_search: the `test_mode` branch in `page/context.rs` is gone; `bedrock_client_present()` ports `SmartSearch.bedrock_client` (`bedrock.yml` vault path or encrypted credentials fall back; `RAILS_ENV=test` reads `credentials.test.yml`'s `bedrock_creds`).
- `7b19454d52b` (shared, additive) `RowAttrs` versions a `quizzes` row: `quiz_data` spliced as stored, `attachment_associations` slices.
- `570a3078968` quiz versions: every Rust quiz save versions real attributes (API/classic create, update, publish, destroy, `quizzes#new`, question `did_edit`, date details, module item rename). Row fixes the versions exposed: `last_assignment_id` (`set_defaults`), API create starts `created`, no `last_edited_at` on classic writes, `did_edit` points and unpublished count, API publish with no questions sets 0 points, quiz-built assignments get `lti_context_id`, v1 and no `allowed_attempts`; API destroy cascades like classic destroy. Quiz show/history log after rendering; `quizzes#index` logs (it never did); all_quizzes logs `quizzes.next:` for token requests only; quiz logs carry `membership_type`.
- `915ad06698d` log-then-fallback: collaborations/conferences pages and API index, `courses#show` API and HTML, syllabus, discussions/announcements index and topic show, modules index (progression evaluation too) now write only after rendering. Shared `db/asset_access.rs`: context codes (`syllabus:course_1`) store a nil `display_name`, as Rails' `asset_display_name` does.
- `5f51cd44129` (shared, additive) `RowAttrs::alias_time`: Psych aliases a time two attributes share (`submitted_at = assessed_at`).
- `d79e3a56e8a` live assessment `LearningOutcomeResult` versions; `attempt` nil; a missing `rubric_criterion` no longer rescales the score to the default 5 points (Rust had 2.5 where Rails has 1.0).
- `50f88235053` module duplicate splices a copied page's associations into its version as text, keeping its anchors.

cp15 requests moved: none. These targets were wrong writes, not proxied requests.

## Gates (final on HEAD `450eb6ad613` plus this work)
- Gate 1: quiz_versions 16/16 HTTP; every quiz and linked-assignment version equal parsed, raw equal once top-level keys are sorted (Rails writes a loaded record's touched attributes first; same allowance as w15 LOD). asset_log 18/20 (the 2: `QUIZZES.options` keyed by each twin's quiz id), every AssetUserAccess column equal. smart_search 3/3. dup_pr_versions 4/5 (`new_positions` keyed by ids), all versions equal parsed and sorted-raw. live_versions 2/2, versions equal.
- Gate 2 (rust mode, check-suite ids): 24 files, 956 examples, 0 failures (quizzes API/selenium, courses_api 427, context_module_items 121, collaborations, conferences, syllabus, smart_search, modules, discussions and announcements index, courses); then live assessments 13, context_modules_api 98, peer_reviews_api 58, peer review selenium 48, wiki_pages_api 55, quizzes_api 109: 0 failures.
- Gate 3: 834 served by Rust vs 9 proxied on the touched pages (collaborations/conferences not configured, page without a login, topic duplicate, masquerade); 116 vs 2 on unit E routes.
- Gate 4: the cp15 binary fails quiz_versions (10/16 HTTP, version counts 1-3 vs 2, no assignment versions) and asset_log (STATE_DIFF); the pre-fix binary fails live_versions (no versions, score 2.5).

## Left
- WikiPage versions from `pages/json.rs encode_version_yaml` carry no Psych anchors: equal parsed, not raw. Pages-area-wide.
- Raw key order of updated rows (quiz, LOR) follows Rails' touched-attribute order only partly; parsed equal.

## Cost
Rust +1004/-413 in `crates/` over 7 commits, plus fixtures in `rust/scripts/audit/w16/`. No new dependencies. Slowed by 10-minute release builds and a long commit queue.
