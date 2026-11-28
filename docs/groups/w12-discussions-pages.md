# Wave 12: discussions-pages (slot 10)

Area: `routes/discussions*`, `routes/pages*`, `serializers/src/discussion.rs`.
Parity scripts: `rust/scripts/discussions-pages/http_diff_*.sh` (each compares Rails and Rust, and DB side effects where there are writes).

## Commits (cp11 requests moved)
- `d934bc03c09` group HTML: announcements, topics index/show/new/edit on `GroupShell` (~80)
- `e51bdb50ba3` group wiki pages index/show/edit and 401s (23)
- `9006ba31767`, `5596c52bf38`, `879e293f7f8` shared: policy overrides, graphql helper visibility, dotted `raw_env_keys`
- `200fa08eea6` module progression (21), wiki `assignment_json` overrides (24), SIS settings (9), entries and stream items
- `09b1283554e` graded first entries, group-set create, conditional-release edit (~13)
- `e465bff997c` announcement create (3); `0dec90399a0` update keeps stream items (5)
- `0d7fdb1cae7` horizon wiki pages (4 of 5); `457b0715b15` mobile brand overrides (2)
- `f454e652274` topic `messageable_users` (4)

## Gates
Gate 1: every parity script identical, including DB rows (groups 39/39, topic_create 11/11, entries 7/7, pages_cr 48/48, horizon 7/7, messageable 12/12). Gate 2: discussion_topics_api 245, pages_api 140, wiki_pages_api 55, announcements, groups, modules and course wiki specs pass in both modes; one rust-only flake in create_edit_assign_to passed on two reruns. Gate 4 run once: breaking group announcement `create` failed 6 examples.

## Allowed differences
- Stream item YAML style (Psych vs Rust); values are equal.
- `messageable_users` order: Rails' scope has no ORDER BY (heap order), Rust returns id order; the script compares as sets.

## Blockers
- `discussion_topic#update`/create/duplicate with an assignment, wiki linked assignment (~20): needs the assignments area's `update_api_assignment` core.
- LLM summary and insight (4): external service.
- Broadcasts when Notification rows exist: BroadcastPolicy is not ported anywhere.
- `api_user_content*`, media iframes (~60): owned by user-content (slot 17).
- `javascript_csp` cross-root pages (3): page-shell CSP.
- Multi-module module actions: Rails has no ORDER BY (nondeterministic).

## Not done (not blockers)
One-request tail: non-canonical wiki show, immersive_reader, destroy with attachment, entry update attachment/plaintext, non-UTC user time zone, partial stream clears, horizon duration update. Leftovers: `/scratch/wave12-leftovers/discussions-pages/`.

| Cost | |
|---|---|
| Wall time | 2026-11-27 15:40 to 2026-11-28 ~08:00 UTC |
| Builds | ~26 release builds, ~15-19 min each |
| Model | Opus, low effort |
