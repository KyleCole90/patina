# Wave 16: rcgc-tail (slot 2)

Ported all 85 remaining unregistered routes across the 11 calendar/groups/comms/context controllers (104/104 kept total; `join.py` on `7f427b09864`: `{'yes': 104}`, 0 left). Gate scripts: `rust/scripts/routes-calendar-groups-comms/` (`run.sh <set> <seed>`).

## Commits (85 of 85 remaining; nothing left)
- `98d996a6291` (23) `calendar_events` web writes (`create`/`update`/`destroy` on course/group/user/account) and HTML/JSON pages (`groups`/`accounts` `new`/`edit`, `groups`/`users`/`accounts` `show` with `asset_user_access` logging). G1 `cal_writes` 30/30, `b2_pages` calendar 20/20; G2 `calendar_events_api` 284 (7F vs ext 10F), `calendar2_event_create` 43/43.
- `8e16d2853b2` (36) `groups` & `group_categories` web writes, `add_user`/`remove_user`, category web `index`/`show`, API `import`/`import_tags` CSV uploads, plus `members`, `unassigned_members`, `accept_invitation`, and `new`. G1 `group_writes` 24/24, `cat_writes` 29/29, `b2_pages` groups 27/29 (2 heap-order diffs); G2 `group_categories_api` 70/70, `groups_api` 124 (5F vs ext 6F), `groups_{navigation,admin,student}` 27/27, `groups_teacher` 43 (1F both).
- `6ab6ae28150` (8) `announcements` group show + account index/show (3), `pseudonyms/:id/register/:nonce` confirmation alias (1), and public Atom feeds for `groups` and `conversations` (4 routes / 2 Axum paths). G1 `b2_pages` ann/reg 11/11, `b3_feeds` 8/8; G2 `announcements_api` 40 (2F both), `conversations_api` 140 (2F both).
- `7f427b09864` (18) `communication_channels` web destroy/index, push delete, `reset_bounce_count`, bounced/unconfirmed JSON+CSV reports, bulk reset/confirm (10); `context` `undelete_index`/`undelete_item`, `object_snippet`, group `roster_user`, course/group `usage` (8); Gate 1 scripts (`seed_b1.rb`, `seed_b2.rb`, `cases.py`, `diff.py`, `run.sh`). G1 `cc_writes` 23/23, `undelete` 14/14, `b2_pages` context/cc 23/23; G2 `communication_channels_api` 25 (3F both), `communication_channels` 10/10 (ext 2F).

## Gates & Fallbacks
- G1 regression: `redirects` 47/47, `conversations` 46/46, `groupshow` 23/24 (1 pre-existing Rails self-diff on ENV `group` JSON key order). `table_tests::route_table_builds` pass (1/1).
- G2 (12 specs, 806 examples): **0 rust-only failures** (external 26F vs rust 20F; Rust passed 6 examples external Rails failed).
- G3: `served="rust"` **2477 / 2481 (99.84%)** during Gate 2; 4 proxy fallbacks (3 pre-existing `SNS push notification endpoint creation`, 1 `confirm while logged in`; 0 from ported routes).
- G4: broke auth guards in `context_pages/undelete.rs` (`undelete_item`); G1 `undelete` dropped 14/14 -> 13/14 catching `DIFF course undelete group_category outsider [403 ]` (status 403 vs 200, body, headers). Reverted cleanly.
- Intentional fallbacks: Rails 500s (`accounts/announcements`, `accounts/group_unassigned_members` `MissingAttributeError`, `GET /communication_channels` `UrlGenerationError`, `groups#new` 406/500), logged-out HTML `/login` redirects, complex-model undelete restores, non-UTC/HTML edge cases.
- Allowed diffs: IDs/UUIDs/timestamps/tokens normalized; `GET /groups/:id/members` array order (Rails `Group#users` has no `ORDER BY`, so Postgres heap order varies); `groupshow` pre-existing Rails self-diff.
- Shared-layer changes: none (`crates/db/src/lib.rs` exports two new modules).

| Cost | |
|---|---|
| Wall time | 2026-12-01 20:43Z to 2026-12-02 00:23Z |
| Rust lines | crates +7397 / -140 in 4 commits; gate scripts +556 / -17 |
| Slowed by | 20-minute musl release builds (4) and commit lock waits |
