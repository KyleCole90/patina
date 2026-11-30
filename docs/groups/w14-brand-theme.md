# Wave 14: brand-theme (slot 3)

2026-11-30 08:31 to 13:55 UTC. 4 commits moved 41 cp13 requests to Rust. Gate scripts: `rust/scripts/brand-theme/side.sh {cfg,mfe}` (`rails_only.sh` probes one side).

## Commits (cp13 requests)
- `aec8a692317` (shared, jobs) `RubyValue::ActiveRecordKey` and `Target::ActiveRecordKey`: `!ruby/ActiveRecord:BrandConfig <md5>`. Additive.
- `ed9e6af3849` (shared, page) theme notice and MFE indicator (`theme editor preview notice in a context` 3, `session state` 3): the notice's `editing_brand_config` text, a course or account context, and the sub-account note; `editing_brand_config` is no longer an unported layout param. Both layouts render the microfrontend override indicator, with `button_to`'s token when forgery protection is on. `Session` gains `brand_config_default` and `microfrontend_overrides`, both additive. Group contexts still fall back.
- `c94c5a67fd0` brand_configs (`theme-preview` and `theme-preview/` 16, `GET` 5, `POST` 7, `save_to_user_session` 4, `save_to_account` 1, `theme_editor active brand config` 2): `show`, `index`, `create`, `destroy` (also as a POST with `_method=delete`), `save_to_user_session` and `save_to_account`. `create` writes the config (md5 from Ruby's `Hash#to_s`, variables as HWIA YAML), a Progress and `save_and_sync_to_s3!` on Progress::Work. Rails' worker runs the job: it writes the variables files, and no SASS compiles, so the "SASS through Node" concern doesn't apply. `save_to_account` enqueues `BrandConfigRegenerator.process_sync` as a singleton. The theme editor page reads a session preview or the account's own config. Still falls back: refusals (unauthorized, branding not allowed), parent configs, k12, image uploads, textarea variables (`Sanitize`), CSS/JS overrides.
- `c9ddae9370e` gate scripts.

## Gates (final run on a build rebased onto `02b01d3a1b5`)
- G1: `cfg` 27/27 (refused student, sub-account redirect, header-login session, every action, form destroy, DB rows, progresses and job handlers); `mfe` 14/14 (dashboard, course, bare theme editor, account page, forgery on). An allowed difference: the shared theme's id, which comes from a fresh setup per side.
- G2 (external / rust): theme_editor 14/14, 14/14; microfrontends_release_tag_override 3/3, 3/3; shared_brand_configs_api 8/8, 8/8; sign_in_page 11/11, 11/11; navigation 11/11, 11/11.
- G3: 319 rust / 14 proxy in the G2 run. Every brand_configs and theme_editor request was served by Rust. Proxied: `login/canvas custom brand_config` 10, plus `no site admin` 3 and `remember_me` 1, which other areas own.
- G4: with save_to_user_session redirecting to `brand_configs`, theme_editor_spec failed :77, :172, :190 and :201. Reverted.

## Left, with reasons
- `login/canvas custom brand_config` (10): **blocked on page-shell.** The classic login page is hand-built and differs from Rails even without a brand: no favicon or noscript, a different INST and body class, no `top_navigation_tools`. Once page-shell renders it through the shared layout, the shell's brand config applies with no further work.

| Cost | |
|---|---|
| Wall clock | 2026-11-30 08:31 to 13:55 UTC |
| Ruby covered | brand_configs_controller (277), brand_config model paths, `_static_notices`, `_microfrontend_override_indicator` |
| Rust lines | +1196 / -20 in crates (including 2 JSON fixtures and the 310-line preview template), +367 in gate scripts, 0 dependencies |
| Shared changes | core `yaml.rs`, jobs `ruby.rs`, `page/layout.rs`, `page/shell.rs`, `layout.html`, `bare.html`, `session.rs` |
| Slowed by | release builds of 15 to 20 min at load 20 to 35; a commit-paths client killed at the 30 min tool limit while waiting on the lock (its request landed anyway); one `git stash` during the rebase, before the no-stash rule (the dropped entry was mine) |
