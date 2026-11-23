# Wave 1 shared piece: flag adapter, JSON params, audit writer (slot 3)

**Built.**
1. `web::policy_flags::PolicyFlags`: one `canvas_policy::Features` adapter whose `settle` runs a rule, loads the flags it asked for, and asks again. Three copies are gone: `AskedFlags` (accessibility), `FlagCache` plus its `FromEval` (grading-config), and the page `Flags` cache (`page/context.rs`).
2. `api::Params` is one Rails `params` tree. It is a line-for-line port of Rack 3 `_normalize_params` for form keys, keeps a JSON body's types (`Param`), and puts query keys over the body as `request.parameters` does. It enforces Rack's limits: depth 32, 4096 pairs, and JSON `max_nesting` 100. Past a limit the request goes to Rails, which answers 400. `serve_json` is the opt-in for handlers that read typed values. `Call::json` and `Params::pairs` are removed, and dev-keys and grading-config read the tree. Proof: the grading standards page's JSON create and update (`/courses|accounts/:id/grading_standards[/:id]`) are now served by Rust.
3. Auditors: `db::auditors` writes `auditor_feature_flag_records` into its month's partition. That is the only auditor these writes touch, because grading-config writes record nothing. With it, Rust serves feature flag `update`, `delete` and `accept_early_access_terms`, with validations, audit rows, root-account and `touch_context` touches, and the EAP settings YAML.

**Fallbacks (named):** `after_state_change_proc`, an early access feature's acceptance check, a custom transition from no state, a missing audit partition, and account settings that aren't empty.

## Gates
1. **HTTP parity.** Before and after counts are on the same slot-3 DB state.
   - accessibility `http_diff.py`: 724/724 before and after (312 served by Rust).
   - grading-config `http_diff.sh`: reads 1116/1116 before and after. Writes went from 40/41 to 49/50, with 9 new JSON cases. The one difference is the known Rails 500 `error_report_id`.
   - dev-keys: reads 462/462 and writes 45/45. One early run showed 3 binding-row diffs from Rails' `DeveloperKey.default` memo, and 3 reruns were clean.
   - flags reads: 222/222.
   - New `scripts/flags/write_diff.sh`: 45/45 identical in response and rows (flags, audit, touches, settings). 44 of them were served by Rust, and `canvas_k6_theme` falls back.
   - page parity `run.sh`: 23/23, 0 diffs.
   - flags `differential.sh` logic on slot 3: seeds 1, 2 and 3 each 11250/11250.
2. **Check suite** (rust mode and external mode, suite ids): feature_flags_api 17/17 and 17/17, tutorials 15/15 and 15/15, account_admin_grading_schemes 8/8 and 8/8, sub_accounts/grading_schemes 10/10 and 10/10. grading_standards was 9/9 external and 8/9 rust. The rust failure was `:99`, the `fixDialogButtons` JS error that grading-config.md lists as a flake in both modes. Of 2 reruns, one passed 9/9.
3. **Served by Rust** during gate 2: all 26 flag and grading-standard writes were served by Rust with 0 fallbacks. 3 method-override POSTs on unregistered paths went to Rails.
4. **Negative control:** with on and off swapped in flag updates, `tutorials_spec.rb:148` failed. After the revert, 15/15 passed.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23 15:23:44Z to 16:27Z |
| Rust lines | +1152 / -457 in crates, plus 242 of gate scripts |
| Commits | afce912ec7d, 07993b7ee94, c33bc169ab0, 33158e56496, f3530e7f6a6, aa40670357c, 4c0dae12676, 721df484af4, 475773c3197, b8bc8493e56, 2581aa5ff07, 650ad4988cb, 7fab18e4ec4, 287a44d51b7 |
| Shared changes | `api` Params and Call (API removal, all callers migrated). `flags::Definition::touch_context`. `db` re-exports `PgConnection`. New dep `indexmap` in web, already in Cargo.lock. |

**What slowed me:** HEAD broke twice from other workers' work: duplicate policy facts, and eportfolios reading `Call::json` after I removed it (the parent migrated eportfolios). I built from a pinned worktree. The security review twice caught unbounded recursion in the params parser. Follow-up: `NoFlags` in dev_keys.rs and eportfolios.rs still falls back whenever a rule reads a flag. `PolicyFlags` could replace it.
