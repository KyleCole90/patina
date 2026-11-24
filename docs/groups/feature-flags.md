# Route group `feature-flags`

**Ported (14 of 14 routed actions; 1,653 of 1,653 check-suite requests = 100%):** `feature_flags#{index,enabled_features,show,update,delete}` across accounts, courses, and users; `feature_flags#accept_early_access_terms` (accounts); `feature_flags#environment` (`GET /api/v1/features/environment`, ported in wave 4). Wave 4 also lifted `read grant not ported` (full `canvas_policy` `"read"`), `early access program check` (root YAML + `manage_site_settings`), and `account settings YAML` (`canvas_core::yaml` decode/encode).
**Named fallbacks (0 check-suite hits):** `after_state_change_proc`, `custom transition from no state`, `brand account below the root`, `audit partition missing`, `Account.{site_admin,default} creation`, `api_find with a non-numeric id`, `cross-shard id`, `deleted course with a token`.

## Gates
1. **HTTP parity** (slot 13, `f75179afb09`, `table_tests` 1/1, `/health_check` 200 OK): **230/230 reads** (`rust/scripts/flags/http_diff.py`, incl. `/api/v1/features/environment`, ETag/304, unauthorized) and **45/45 writes** (`rust/scripts/flags/write_diff.sh`, status, headers, body, DB/audit rows) — **275/275 identical, 0 diffs**.
2. **Check suite** (10 primary files, **161 examples**, slot 13, check-suite IDs only):
   - **API:** `feature_flags_api_spec` 17/17 (34s Rails / 15s Rust).
   - **Selenium:** `account_admin_settings_spec` 28/28 (107s/99s), `admin_settings_announcements_spec` 10/10 (57s/53s), `admin_settings_tab_spec` 36/36 (139s/130s), `analytics_2.0_spec` 5/5 (23s/16s), `sub_accounts/settings_spec` 8/8 (42s/40s), `browser_operations/alerts_spec` 11/11 (30s/29s), `terms_of_use_spec` 8/9 Rails vs 9/9 Rust (173s/34s; Rails flake `:86`), `rcs/alerts_spec` 10/11 Rails vs 11/11 Rust (35s/28s; Rails flake `[1:2:1:5]`), `sis/admin_settings_tab_spec` 26/26 (138s/152s).
   - **Total: Rust 161/161 pass (0 failures, 596s); external 159/161 pass (2 Rails-only flakes, 778s).**
3. **Served by Rust** during gate 2: **1,215 of 1,215 `feature-flags` requests (100.0%, 0 fallbacks, 0 DB errors)**; 1,771 of 2,145 total requests (82.6%).
4. **Negative control** (HEAD `71c492b3fec` + `table_tests` 1/1): changing `accept_early_access_terms` (`writes.rs:364`) to return `{"early_access_program": false}` failed `spec/apis/v1/feature_flags_api_spec.rb:979` (16/17). After revert (`/health_check` 200 OK), 17/17 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-24T08:33:36Z to 2026-11-24T09:39:00Z |
| Ruby lines covered | 479 (185 code), per `route-groups.md` |
| Rust lines | 1,029 total (`db/src/feature_flag_writes.rs` 110, `routes/feature_flags.rs` 554, `writes.rs` 365); wave-4 `+357/-84` |
| Commits | Prior `177df2e96bd`, `721df484af4`, `650ad4988cb`; wave-4 `f75179afb09` and this report |
| Shared-layer changes / deps | none / none |

**Blocked / slowed:** shared-checkout build contention across wave-4 workers (built in detached worktree `/scratch/wt/outcomes_ff`), `.git/index.lock` queuing, and `write_diff.sh` requiring `CANVAS_WEB_CONTAINER=canvas-test-server-13`.
