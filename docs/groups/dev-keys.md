# Route group `dev-keys`

**Ported (7 of 8):** `developer_keys#index` (JSON), `#create`, `#update`, `#destroy`, `#lookup_utids`, `developer_key_account_bindings#create_or_update`, `scopes_api#index`. `TokenScopes` comes from Rails' route table, so `scripts/dev-keys/gen-scopes.sh` writes it to `routes/dev_keys/scopes.json`. Rerun it when `config/routes.rb` changes.
**Not ported:** `GET /accounts/:id/developer_keys` (HTML). The page needs `Account#tabs_available` (about 25 permission- and flag-gated tabs, `tab_configuration`, LTI tabs), which every account page shares. It belongs in `page/nav.rs`, not in this group.
**Fallbacks (named):** LTI keys (registration, tool configuration, `is_lti_key`), validation errors, `DeveloperKey.default`/`Account.default` creation, `protect_default_key`, token invalidation on scope removal, a bad CSRF token, unknown binding states, non-numeric ids, masquerading.

## Gates
1. **HTTP parity** (`scripts/dev-keys/http_diff.sh`): 462 of 462 reads byte-identical (status, content-type, link, cache-control, pragma, www-authenticate, ETag/304). 44 of 44 write responses and the final `developer_keys`/bindings rows are identical. Allowed differences: random `api_key`, write times, and ids, which are normalized by kind and order. Rust served 671 of 699 requests. The 28 fallbacks are all named, and 20 of them are `?id=abc`.
2. **Check suite** (41 examples, 3 files), Rails-only and Rust in one session: developer_keys_spec 13/13 and 13/13, scopes_api_controller_spec 4/4 and 4/4, account_admin_developer_keys_spec 24/24 and 24/24. No example fails in both modes.
3. **Served by Rust** during gate 2: 111 of 118 JSON requests (94%). Fallbacks: `Account.default creation` 4, `DeveloperKey.default creation` 2, `LTI developer key` 1. The 27 HTML page loads were proxied (not ported). All 3 deletes fell back, because no specced default key exists and Rails would create one.
4. **Negative control:** forcing every binding write to `off` failed 4 selenium examples (`:176`, `:200`, `:221`, `:240`). After the revert, 24/24 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23 12:50 to 13:35 |
| Ruby lines covered | 2008 (1135 code), per route-groups.md |
| Rust added | 1500 (db 351, routes 1149); generated scopes.json 2639; scripts 398 |
| Commits | 7d90d85aa4e, 03a4e2d8b8c, 88a251fc95c, a6bf073147a, 702cb7f5b8c, d00a88671da, and this report |
| Shared-layer changes | `88a251fc95c` api: `serve_json` (opt-in JSON body as `Call::json`) and a central CSRF check that falls back. `a6bf073147a` ctx: a missing `Account.default` falls back instead of returning 500, and the dead `NoDomainRootAccount` is removed. |

**What slowed me:** another worker added `Params::pairs` at the same time and the build broke until they removed the duplicate. The first write diff matched ids across tables, which collided, so it now normalizes per kind. Rails' process-wide `DeveloperKey.default` memo outlives the harness reset, so Rails deactivates or deletes its own default key, which Rust can't predict. Those requests fall back.
