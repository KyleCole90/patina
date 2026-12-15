# w26 split-web: canvas-web split into crates

canvas-web (rust/crates/web, ~590k lines) was one crate, so every edit
rebuilt all of it. `rust/scripts/split-web/split.py` now splits it; the
split ran on rust-port 935ed25bb9a and landed as 8559a3a9dd0 (Cargo.lock first in 565e463de05).

## Layout
- `canvas-web-core` (crates/web-core): everything outside `src/routes/`,
  plus every route item that more than one area crate uses, and what those
  items use, at their old module paths. 132,678 lines.
- 14 area crates (crates/web-<crate>, groups.txt maps areas to crates):
  each depends on canvas-web-core only, never on another area crate.
- `canvas-web` (crates/web): `app()` and the route table, 124 lines.

| crate | lines |
|---|---|
| canvas-web-core | 132,678 |
| canvas-web-graphql | 61,747 |
| canvas-web-courses | 40,745 |
| canvas-web-lti | 38,271 |
| canvas-web-quizzes | 37,947 |
| canvas-web-submissions | 36,611 |
| canvas-web-accounts | 35,671 |
| canvas-web-auth | 35,113 |
| canvas-web-groups | 34,780 |
| canvas-web-modules | 32,190 |
| canvas-web-grading | 30,003 |
| canvas-web-users | 27,736 |
| canvas-web-assignments | 26,337 |
| canvas-web-discussions | 17,407 |
| canvas-web-files | 14,000 |
| canvas-web | 124 |

How: modgraph.py reads the crate as text (module tree, top-level items,
references by name). split.py seeds canvas-web-core with all non-route
code and every route item another crate references, takes the closure,
and writes each module's items to core or its area crate. A module with
items on both sides keeps its file in both; the area half starts with
`pub use canvas_web_core::routes::<path>::*;`, so `crate::`/`super::`
paths are unchanged. Items in core become `pub`. Hand fixes:
`api::reroute` calls the route table through `routes::TABLE`, which
`canvas_web::app` sets; area crates `#![allow(hidden_glob_reexports)]`.
No logic changed; the route table and every area's `routes()` are byte
for byte the old ones.

## Verification
At the landed base 935ed25bb9a:
- Gate build (`-p canvas-server`, musl, via cargo-slot.sh) passes.
- Commit-guard tests pass (table_tests 1, introspection::tests 2).
- rust_routes.py output is identical: 3,387 routes.
- `Fallback(` count is unchanged: 56 before, 56 after.
- The landed tree is identical to the verified worktree.

At the earlier base 38d1f3d6a6f (same script):
- Route coverage is identical to rust/oracle/route-coverage.tsv:
  2,783 registered, 69 param, 0 unregistered.
- A 14-spec-file sample (291 examples, slots 16-17) passed 290.
  Rust served 2,114 requests; 0 were proxied. The one failure,
  discussion_topic_show_spec.rb[1:4:2], also fails on Rails alone
  and passes on a rust-mode rerun.

migrate.py was tested on copies of 3 real worker diffs:
- graphql: clean; cargo check passes.
- shell-dashboard: clean, 54 files including new ones; cargo check
  passes.
- assignments-pages: 2 conflicts that also occur without the split,
  because its base was behind HEAD.

## Build times and memory
| build | wall | largest rustc | build peak RSS |
|---|---|---|---|
| unsplit, cold gate (46c1642d23b) | 3,286s | 24.1 GB | 22.9 GB |
| split, cold gate, default 32 jobs | 584s | 5.6 GB | 36 GB |
| split, cold gate, 8 jobs | 857s | 4.3 GB | 21.9 GB |
| commit-guard test build, split | 490s | | |

The wave's timing.log has a median full build of 3,565s (n=28).
At 32 jobs, four concurrent cold split builds could reach
~144 GB, so cargo-slot.sh now defaults CARGO_BUILD_JOBS=8
(4 x 22 GB). An edit to one area crate rebuilds that crate
and the thin canvas-web; an edit to web-core rebuilds all of
them.

## Left
- Moving workers onto the split: run
  `python3 rust/scripts/split-web/migrate.py [--dry-run] <worktree>`
  on a detached pre-split worktree. It saves the full diff and
  untracked files under /scratch/split-web-migrate/<name>.<time>/.
  It 3-way merges each file onto rust-port, and writes .rej and
  prints NOT CLEAN for hunks it can't place.
- web-core is still 133k lines. Items move into it whenever
  another area uses them, so shrinking it means moving shared
  route helpers out of `routes/` into real core modules.
- The split build has more warnings than the monolith, mostly
  unused imports in the two-sided modules; none are errors.
