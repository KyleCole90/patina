# Route-group worker recipe

You port one route group from Rails to Rust. Rust sits in front of Rails: a route Rust registers is served by Rust, everything else is proxied. "Done" for the whole project is Rust alone passing `rust/oracle/check-suite.txt`. Don't edit this file.

## Read first
- `rust/docs/architecture.md`, `route-groups.md` (your group's row and "What each group owns"), `route-actions.tsv` (your actions), `policy.md`, `test-mode-contract.md`.
- The crates: `core`, `db`, `flags`, `policy`, and the web crates (see "Where the web code lives"): `web-core` (`api/`, `conditional.rs`, `ctx.rs`, `page/`), the area crates (`web-auth`'s `routes/feature_flags.rs` is a worked example of a ported group and its fallbacks).

## What you port
Every action in your group that the check suite hits (`route-actions.tsv`). Behavior must match Rails for every input the check suite sends: status, headers the frontend or specs read, JSON shape and values, HTML via `page/`. For an input you can't model yet, hand the request to Rails the way `api::serve` does, with a named reason. Never guess. Writes are in scope; port their side effects (rows, jobs, audit records) as Rails does them.

## Files you own
- `crates/web-<crate>/src/routes/<group>.rs` (already wired into the route table; add your routes in its `routes()`), and any `crates/web-<crate>/src/routes/<group>/` submodules. `rust/scripts/split-web/groups.txt` names the crate of each group.
- New db files `crates/db/src/<group>_*.rs` or new table files no one else has. New policy model files `crates/policy/src/<model>.rs` per `policy.md`. New templates under `crates/web/templates/<group>/`.
- A `mod` line in a shared module list (`lib.rs`, `mod.rs`) or a workspace member in `rust/Cargo.toml`: commit it with `commit-paths.sh` in the same request as the file it points to, like any other shared-file line (a `use` re-export, a dispatch call). The 3-way merge keeps other workers' lines, and the guard build checks the result.
- If you must change an existing shared function (in `api/`, `ctx.rs`, `page/`, a db file another group added), keep it backwards-compatible, make it a separate small commit containing only that change, and say so in your report.
- Never commit `Cargo.lock`; the parent does. Don't add crate dependencies unless you can't avoid it, and report any you add.
- Never use `--no-verify`.
- Never use `git stash`: `refs/stash` is shared by every worktree, so a stash or drop in yours changes everyone's.
- Commit with `COMMIT_BASE=$(git -C <your worktree> rev-parse HEAD) rust/scripts/commit-paths.sh <message-file> <paths>...` (paths under `rust/` only), after copying those files from your worktree into the shared checkout. `COMMIT_BASE` is the commit your copies are based on. Where HEAD changed one of your paths since that base, your change is 3-way merged onto HEAD; on a conflict the commit is refused, and you rebase your worktree and copy again. Without it, a whole-file copy from an older base silently reverted other workers' commits twice in wave 12. Queued commits land in batches, each batch checked by `rust/scripts/commit-guard.sh` (it must compile and the route table must not collide). Never `git add` or `git commit` in the shared checkout: the shared index goes stale and a plain commit can revert another worker's work. Messages under 60 chars per line, ending with `refs none` and `flag=none` lines. Commit the files your change depends on together. A refusal exits 1, but the agent shell runs a multi-line command to the end even under `set -e` (wave 18 read a refused request as landed because a later `git log` exited 0): run each `commit-paths.sh` call as its own command, and confirm the commit with `git log` on `rust-port`.

## Where the web code lives
canvas-web was one 590k-line crate; wave 26 split it (`rust/docs/groups/w26-split-web.md`) so an edit rebuilds only its own crate:
- `crates/web-<crate>/src/routes/<group>/`: each route group lives in one area crate (`rust/scripts/split-web/groups.txt`). Area crates depend on `canvas-web-core` only, never on each other, so they build in parallel.
- `crates/web-core/src/`: everything outside `routes/` (`api/`, `page/`, `ctx.rs`, `session.rs`, ...), plus the route items that more than one area crate uses, at their old module paths. A route module with such items has two halves: `crates/web-core/src/routes/<group>/x.rs` holds the shared items (all `pub`), and the area crate's `x.rs` starts with `pub use canvas_web_core::routes::<group>::x::*;`, so `crate::routes::...` and `super::` paths work the same in both crates.
- `crates/web/` (`canvas-web`): `app()` and the route table (`src/routes/mod.rs`); `templates/` and `tests/` stay there.
- To call another group's item from your group, move that item (and whatever it uses that isn't already there) into its module's core half and make it `pub`. An area crate can't name another area crate. Edits to `web-core` rebuild every area crate, so keep it to shared code.
- For edit feedback, `cargo check -p canvas-web-<crate>` (through `cargo-slot.sh`, same target dir and profile); gates still build `-p canvas-server`.

## Never end your turn to wait
If you need to wait for a build, a spec run, a job or another worker, run one blocking shell command that waits (a `for` loop with `sleep` that checks the condition, or the run itself in the foreground). Ending your turn ends your task. Reply only when your report is committed or you have a named blocker.
If the shared checkout doesn't build because of someone else's file, build from a private `git worktree add /scratch/wt/<name> HEAD` instead of waiting. New crates go into `rust/Cargo.toml` through `commit-paths.sh`, in the same request as the crate.

## Before every gate
- Run `CARGO_PROFILE_DEV_DEBUG=0 cargo test -p canvas-web --lib table_tests` (no debug info: ~5x faster to build). It fails if your routes collide with another group's (same path registered twice). Never register a path another group already owns; grep `crates/web*/src/routes` first.
- Your final gates run on a build of current HEAD plus your own commits, with every group's routes in it. A private worktree pinned to an older commit is fine while you work, but rebase it onto HEAD before the final gates, and confirm the Rust server answers `/health_check` before trusting a result.
- A parity diff that only differs in the order of a list Rails builds without ORDER BY is not a pass by luck: normalize that one field in the diff and say so in the report.

## Security
- Redirects go through `crate::redirect::found` (it escapes the body like Rails). Never interpolate request-derived text into HTML without escaping.
- Port every authorization step a Rails before_action does, before any fast path. Parity diffs only cover the requests you send, so add a request from a user who must be refused.

## Infrastructure
- Your slot number `n` is in your brief. Use DB `canvas_test_<n>`, Redis DB `<n>+1`, Rails server `canvas-test-server-<n>`, Rust server `canvas-rust-test-server-<n>` (`rust/scripts/rust-test-server.sh` with `CANVAS_RUST_SERVER_ARGS`, `rust/scripts/both-modes.sh` with `SLOT=<n>`).
- Build with the `gate` profile in one stable target dir of your own, reused for every build (incremental: an edit rebuilds in 1-5 minutes; the first build, or one after rebasing onto a much newer HEAD, takes 35-40 and peaks near 28 GB):
  ```
  CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 CARGO_TARGET_DIR=/scratch/cargo/<group> \
    /home/kyle/dev/canvas-lms/rust/scripts/cargo-slot.sh nice mise exec rust@stable -- \
    cargo build --quiet --profile gate --target x86_64-unknown-linux-musl -p canvas-server
  ```
  The binary is `/scratch/cargo/<group>/x86_64-unknown-linux-musl/gate/canvas-server`; pass it as `CANVAS_RUST_BIN` (an absolute path works). Gate 1, gate 2 and selenium all run on it. `CANVAS_BUILD_PROFILE=release` (`--release`) only if a gate profile result looks suspect. `cargo-slot.sh` lets only 4 builds run at once, because 16 at once exhausted memory in wave 12 (`rust-test-server.sh` already nices its build). `nice` keeps the commit guard, which every queued commit waits on, ahead of worker builds.
- Don't touch `canvas_bench`, `bench-*` containers, other slots, or `*_spec.rb` files. Keep load moderate (no more than 2 spec processes at once).

## Gates (all required, run them yourself and read the real output)
1. **HTTP parity**: a script `rust/scripts/<group>/http_diff.*` (pattern: `rust/scripts/flags/http_diff.py`) sends each ported action's requests, the ones the check suite sends, to Rails and to Rust on the same DB state and diffs status, relevant headers and body. Report N of N identical, and explain every allowed difference.
2. **Check suite**: every check-suite example in the spec files that hit your group passes with Rust serving (`both-modes.sh` rust mode, check-suite ids only). Compare against the same files Rails-only in the same session; an example failing in both is not yours, so list it.
3. **Served by Rust**: from the Rust server log, count `served="rust"` vs fallbacks for your routes during gate 2, with the top fallback reasons.
4. **Negative control**: break one handler, show which examples fail, revert. Save the break as a patch (`git diff > mut.patch`, then undo it) and run `CARGO_TARGET_DIR=/scratch/cargo/<group> rust/scripts/gate4.sh mut.patch <gate 1 command>`: it rebuilds incrementally with the patch, copies the binary out as `gate4/canvas-server.mutant`, reverts and rebuilds, then runs gate 1 on the mutant. No second target dir.

## Report (under 30 lines) and cost file
Write `rust/docs/groups/<group>.md` (commit it) with: actions ported / fallback (with reasons), the gate results, and a cost table: wall-clock start and end (UTC), Ruby lines this group covered (from route-groups.md), Rust lines you added (`git diff --stat` over your commits), commit SHAs, shared-layer changes you made, and what blocked or slowed you. Your reply repeats the headline numbers.
