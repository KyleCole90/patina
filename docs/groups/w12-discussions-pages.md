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
- Slot 17's resolver already served all of this area's user-content requests; pass 2 found none left.

## Gates
Gate 1: every script identical. Pass 2 runs: graded_update 6/6, csp 5/5, tz 3/3, topic_att 11/11, entries 9/9. Gate 2, both modes: discussion_topics_api 245, discussions edit page 70, topic show 35, the wiki selenium specs and content_security_policy. graphql-writes' `gtopic.sh`/`gcreate.sh` still show 0 diffs on the changed assignments core. Gate 4 (pass 1): breaking group announcement `create` failed 6 examples.

## Allowed differences
Stream item YAML style (equal values); `messageable_users` order (Rails' scope has no ORDER BY).

## Blockers (accepted)
LLM summary and insight; broadcasts when Notification rows exist; module actions over several modules (no ORDER BY). The CSP spec's page also hits slot 17's `youtube_overlay` guard.

## Not done
- Adding an assignment to a topic (update 5, create 4): Rails creates it through the topic's sync save, then runs `update_api_assignment` (two versions, no submissions). One `create_for_topic` call gives one version and a submission. This needs a bare sync create plus undo in the assignments core (`wip-add-assignment.patch`).
- Wiki pages linked to an assignment (3) and their duplicate (1): need a wiki-page mode in that core.
- Graded `add_entry` with overrides, module tags or sub-assignments (4).
- Horizon duration update (1): needs the nested write inside `perform_save`'s transaction.
- Wiki show 401 page (1).

| Cost | |
|---|---|
| Wall time | pass 1 2026-11-27 15:40 to 11-28 07:45; pass 2 11-28 13:50 to 19:00 UTC |
| Builds | ~40 release builds, 15-25 min each |
| Model | Opus, low effort |
