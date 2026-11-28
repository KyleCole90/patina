# Wave 12: discussions-pages (slot 10)

Area: `routes/discussions*`, `routes/pages*`, `serializers/src/discussion.rs`. Parity scripts are `rust/scripts/discussions-pages/http_diff_*.sh`; each compares Rails and Rust responses and, for writes, DB rows (assignment versions included).

## Commits (cp11 requests moved)
- Pass 1:
  - `d934bc03c09` group HTML pages (~80) and `e51bdb50ba3` group wiki pages (23).
  - `9006ba31767`, `5596c52bf38`, `879e293f7f8` shared policy, graphql and layout changes.
  - `200fa08eea6` module progression (21), wiki assignment overrides (24), SIS (9), entries and streams.
  - `09b1283554e` graded entries, group-set create, CR edit (~13); `e465bff997c` announcement create (3); `0dec90399a0` update keeps stream items (5).
  - `0d7fdb1cae7` horizon wiki pages (4); `457b0715b15` mobile brand overrides (2); `f454e652274` topic `messageable_users` (4).
- Pass 2:
  - `6f44ce65d42` graded topic REST update through the assignments core's topic mode (4). It adds `update_for_rest_topic`: the topic save already wrote the sync version, so a final version is written only for further changes, with `due_at` leading.
  - `05249beea9c` CSP for a course under another root account (2), via `page::csp::course_policy_with_flag`.
  - `032b0469944` graded save without `assignment` params (3).
  - `78dc0f7975b` non-UTC user update with zoned dates (1), non-canonical wiki redirect with assignment differentiation, immersive reader mount (1).
  - `83a12b60a8b` destroy with an attachment (1), `plaintext_message` entry edit (1).
- Pass 3:
  - `a45a8251e8a` assignments added on REST topic create and update (9). It runs `apply_assignment_parameters` as Rails does: a bare sync create (`create_bare_for_rest_topic`: no points default, no submission recompute), then `update_api_assignment`, then `publish!` for a published new topic (`publish_for_rest_topic`). That gives Rails' versions and no submissions. A fallback in a later step deletes the bare assignment. Assignment params without assignment rights are a 403. graphql-writes' `create_for_topic` and `update_for_topic` behave as before.
  - `62a452dfb5e` `wiki_page[assignment]` ignored, as Rails does (3): it isn't a permitted field.
  - `41dd330da05` graded `add_entry` with overrides (4).
  - `286ba66c7f6` horizon duration update inside the page save (1); wiki show 401 page (1).
  - `3a42765763a` partial stream clears on a section change; a saved topic's `user_count` counts enrollments, as Rails' single-topic JSON does.
- Pass 4:
  - `b03272bc2b4` `duplicate_assignment`, a new shared function in the assignments area porting `AbstractAssignment#duplicate`. It falls back before any write when side tables would be copied. No existing caller changes.
  - `5089f22fa14` duplicating a wiki page that has an assignment (1).
  - `e2f44e2937b` module-lock stream clears, using the policy crate's module lock evaluation per instance user.
- Slot 17's resolver already served all of this area's user-content requests; pass 2 found none left.

## Gates
Gate 1: every script identical. Pass 2 runs: graded_update 6/6, csp 5/5, tz 3/3, topic_att 11/11, entries 9/9. Pass 3 runs: topic_create 16/16 and graded_update 8/8 (versions, submissions, post policy), entries 11/11, pages_cr 50/50, horizon 10/10, groups 42/42. Gate 2, both modes: discussion_topics_api 245, discussions edit page 70, topic show 35, the wiki selenium specs and content_security_policy. graphql-writes' `gtopic.sh`/`gcreate.sh` still show 0 diffs on the changed assignments core. Gate 4 (pass 1): breaking group announcement `create` failed 6 examples.

## Allowed differences
Stream item YAML style (equal values). A new page version's YAML: Psych anchors its shared Time and zone, and the Rust page encoder writes the same values out (equal on load; seen on duplicates and likely on any new page). `messageable_users` order (Rails' scope has no ORDER BY).

## Blockers (accepted)
LLM summary and insight; broadcasts when Notification rows exist; module actions over several modules (no ORDER BY). The CSP spec's page also hits slot 17's `youtube_overlay` guard.

## Not ported
None of this area's cp11 reasons are left beyond the accepted blockers above. The narrower cases that still fall back are listed in the code by their `Fallback` reasons.

## Flakes
- discussions_edit_page checkpoints example `:1218` failed once and passed once in Rust mode. It sends only GraphQL writes (graphql-writes' area).

| Cost | |
|---|---|
| Wall time | pass 1 2026-11-27 15:40 to 11-28 07:45; pass 2 11-28 13:50 to 19:00; pass 3 11-28 19:30 to 11-29 ~01:30; pass 4 11-29 ~01:45 to ~04:00 UTC |
| Builds | ~56 release builds, 15-25 min each |
| Model | Opus, low effort |
