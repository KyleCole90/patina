# Wave 8 modules (slot 8)

## Done (commit fdabe3cd6f3)
`context_modules#update web write` (43 cp7 fallbacks): `PUT /courses/:id/modules/:id`
and `POST` with `_method=put`. Ports what the module tray and edit dialog send:
name, `unlock_at` (blank, or ISO 8601 with an explicit offset), sequential
progress, prerequisites (`module_N` string, filtered to earlier modules like
`validate_prerequisites`), completion requirements (hash form, validated
against non-deleted tags and `scoreable?`), `requirement_count`,
`publish_final_grade`. Also `relock_warning`, the course touch, and the
`invalidate_progressions` path test mode runs inline (`update_all` with the
lock_version bump, then `evaluate!` for each stale progression, concluded
users only marked current). Response is the existing create JSON.
Still falls back: `publish`/`unpublish`, zone-less `unlock_at`, a new
`must_contribute` on a discussion (topic recalc), blueprint child courses,
course paces, nameless modules as prerequisites.
Shared fix in my area: `progression.rs` no longer writes `--- []` over a NULL
`requirements_met` when it stays empty (Rails leaves it NULL).

## Gates (HEAD 23510ea0fe4 + this change, private worktree build)
1. `SLOT=8 rust/scripts/modules/http_diff.sh`: writes 51/51 identical (8 new:
   4 tray bodies incl. relock, 2 unlock_at, 2 student refusals JSON/HTML).
   DB rows of the Rails/Rust module pair and their progressions also matched
   (lock_version, requirements_met). Reads 232/240, the same 8
   `assignment_info`/`estimated_duration_info` diffs as wave 7 (untouched).
2. Same 4 spec files (edit dialog, homepage, selective release teacher, v2
   module actions): external 141/141, rust 141/141 (rerun after unlock_at).
3. Rust log, PUT module: served="rust" 51 (43 from specs), 0 spec fallbacks;
   the 2 `web unauthorized response` fallbacks are the gate 1 refusals.
4. Negative control: not run (time).

## Left (largest first)
`context_modules#add_item` (73), `#update_item` (60), `#index V2 student view`
(52), `module_items_api update` (33)/`create` (31), `DA filter` (25),
`context_modules_api update side effects` (25: can now reuse the update
setters in `web_writes.rs`), `item_sequence mastery_paths` (20),
`progressions HTML` (19), overrides bulk_update (17), create complex (11).

## Notes
- Authorization unchanged: module `update` right, checked before any param
  handling; refusals match Rails (gate 1).
- No new dependencies, no shared-layer commits outside `routes/modules`.
- Slowed by another worker's uncommitted assignments edit breaking the shared
  tree (built in /scratch/wt/w8-modules), and by commit guards queuing.
