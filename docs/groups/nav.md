# Wave 1: course and account navigation and page shells

**Built:** `Account#tabs_available` and `Course#tabs_available` as pure functions (`page/nav.rs`). They cover the built-in tabs with their permission and flag gates, the saved tab order and `hidden` flags, the unused-content marks, LTI 1.1 `course_navigation` and `account_navigation` tabs from the DB, and the visibility filters. `Tab::html` renders the `SectionTabTag` markup. `page/context.rs` has `CourseShell` and `AccountShell`, which hold the rights, tabs, context crumb and context `ENV` keys (`current_context`, `ACCOUNT_ID`, `CONTEXT_TIMEZONE`, the course `FEATURES`, `badge_counts` with its first-visit row, and the others). `db/nav_tabs.rs` holds the queries. The usage doc is `rust/docs/page-shell.md`.
**Proof pages:** `routes/context_pages.rs` serves `GET /accounts/:id/developer_keys` (HTML) and `GET /courses/:id/accessibility` (`accessibility#index`).
**Fallbacks (named):** K-5, Horizon, smart search, item banks, YouTube migration, `canvas_k6_theme`, `a11y_checker_eap`, non-UTC zones, non-default terms, sub-account crumbs, LTI 1.3 tools, tools with other placements, LTI 2 apps, enabled plugin settings, a student's first badge count, and developer keys of a non-root account.

## Gates
1. **Page parity** (`SLOT=1 rust/scripts/page-parity/run.sh`): **23 of 23 same, 0 diffs** in ENV, DOM and security headers. 22 were rendered by Rust. The student's course case is Rails' 401 page, which Rust hands off. The new cases cover teacher, TA, designer, root admin and a custom Key Manager role. The course has a saved order, two hidden tabs, unused tabs, and three course tools (plain, `default: disabled`, `_blank`) plus an account tool with `visibility: admins`. `--seed` makes all 23 differ.
2. **Check suite**: `account_admin_developer_keys_spec` has 24 check-suite examples. 14 pass in both Rails-only and Rust mode. The 10 `scopes` examples (`[1:1:9:*]`) fail in **both** modes, so they are not this piece's. `lib/api_scope_mapper.rb` (gitignored, written by `doc:api`) is missing, so `/scopes` returns raw resource names and the UI finds no "Assignment Groups" group. `accessibility_checker_app_spec` passes 22/22 in both modes.
3. **Served by Rust** (dev keys rust run): 26 of 32 page loads were served by Rust. The other 6 fell back as `brand account below the root` (site admin users). Before `02b39a05a9c`, all of them fell back as `browser_locale save with callbacks`.
4. **Negative control**: with `devKeysReadOnly` forced true, 9 more examples failed (`:49`, `:69`, `:91`, `:114`, `:309`, `:393`, `:418`, `:430`, `:442`). After the revert, parity is 23/23 again.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T15:23:24Z to 16:07Z (about 44 min) |
| Rust lines added | about 1540 (nav 523, context 551, nav_tabs 212, routes 131, env/layout/shell/mod 125), plus 57 of scripts and a 51-line doc |
| Commits | 46eed8bf8ad, 284a1954cc3, 79693ef727b, ec668a8a0ef, 78498210470, 6d701a3f823, 933fc597a74, d95a986282a, 9c5f1861289, 02b39a05a9c, this report |
| Shared-layer changes | `Shell::load` accepts LTI 1.1 tools whose only placements are course or account nav, and drops `unported::external_tools`. `users::set_browser_locale` now ports the `infer_defaults` rename of a default-named user to their email (02b39a05a9c), which unblocks first page views for every selenium user. |

Blockers: the branch head doesn't build (`routes/eportfolios.rs` uses `Call::json` as a field after 33158e56496), so I built from a worktree at 0f35dd13102 plus my files. This piece carries its own flag cache for `Policy` (`context::Flags`). It should move onto the shared feature-flag adapter when that lands.
