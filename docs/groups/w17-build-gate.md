# w17 build-gate: incremental gate builds

Goal: cut the edit-build-gate loop. Workers built `--release` (incremental
off) for every gate, and gate 4 did a second full build in its own target
dir.

## Numbers

canvas-server, musl, through `cargo-slot.sh`, `nice`, box shared with
wave 17 builds (load 8-36). Peak RSS is the largest rustc (ps every 2s).

| Build | Wall | Peak RSS |
|---|---|---|
| Release baseline (w16/w17 reports, LOG.md files) | 15-90 min per edit, plus 25-80 min slot waits | 9-12 GB (brief); one w17 release canvas_web measured 21 GB at 30 min |
| gate, cgu 256, cold | 42 min | 23.8 GB |
| gate, cgu 256, string literal edit | 97 s | 12.5 GB |
| gate, cgu 256, logic flip, same types | 170 s | 14.5 GB |
| gate, cgu 256, one new `.await` in a handler | 24 min | 18.7 GB |
| gate, cgu 256, `ctx.rs` edit (Ctx) | 29 min | 20 GB |
| gate, opt-level 0, cold | 37 min | 18.9 GB |
| **gate, cgu 4096, cold** | **36.5 min** | **25.1 GB** |
| **gate, cgu 4096, one new `.await` in a handler** | **72 s** | **7.3 GB** |
| **gate, cgu 4096, `ctx.rs` mutant / revert** | **5.0 / 5.0 min** | |
| gate, cgu 4096, rebase over 154 changed crate files | 33 min | 27.8 GB |

Why 4096: canvas_web has ~580 modules, which gives ~1,180 per-module
codegen units. At 256, rustc merges them by size, so any edit that changes
one function's size (a new await, dead code) reshuffled the merges and
recompiled most of the crate. With 4096 nothing merges (1,179 `.o` files).
opt-level 0 saved only 5 minutes cold and would need `RUST_MIN_STACK`, so the
profile keeps opt-level 1.

Memory: a cold gate build or a big rebase peaks at 25-28 GB, above release.
4 slots x 28 GB fits in 128 GB only if not all builds peak at once. Keep
`CARGO_SLOTS` at 4. Most edits peak far lower (7-14 GB).

## Gate 4 and selenium on the gate profile

- Gate 4 (`gate4.sh`, slot 6, accounts-lazy's gate 1):
  - `ctx.rs` mutation (Default Account creation off): 35 of 59 identical,
    24 `default_rows=1/0`, the same as accounts-lazy's release gate 4. Total
    734 s.
  - Leaf mutation (features/environment always 401): 53 of 59, the 5
    pre-existing diffs plus `features environment 200/401`.
  - Unmutated baseline: 54 of 59, matching the release run.
- Selenium, rust mode, slot 6:
  - `srgb_grading_spec`: 30/30 three times on cgu 256 and three times on
    cgu 4096 (61-114 s).
  - `account_admin_statistics_spec` (the opt-level 0 stack overflow):
    6/6 on both. `GET /courses/:id` was served by Rust, with no
    overflow or panic in the log.
  - 1,497 `served="rust"` lines per run.
  - Workers can drop release builds for selenium too.

## Commits

- `1ed6fdd19ec`: `[profile.gate]` in rust/Cargo.toml. rust-test-server.sh and
  parallel-specs.sh build it by default (`CANVAS_BUILD_PROFILE=release` still
  works) and honor `CARGO_TARGET_DIR`. `CANVAS_RUST_BIN` may be absolute.
  Installed into the shared checkout, where servers start.
- `ad43ddf5ff8`: rust/scripts/gate4.sh.
- This commit: codegen-units 4096, group-worker.md and wave17.md
  instructions, and this report.

Bug found while testing: `cp` onto a mutant binary still mounted in the
slot's server fails with "Text file busy", so gate4.sh deletes it first.

## Worker commands

```
T=/scratch/cargo/w17-<name>          # one dir, reused for every build
CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 CARGO_TARGET_DIR=$T \
  /home/kyle/dev/canvas-lms/rust/scripts/cargo-slot.sh nice mise exec rust@stable -- \
  cargo build --quiet --profile gate --target x86_64-unknown-linux-musl -p canvas-server
export CANVAS_RUST_BIN=$T/x86_64-unknown-linux-musl/gate/canvas-server   # gates 1, 2, selenium
git diff > mut.patch; git checkout <file>                                # gate 4
CARGO_TARGET_DIR=$T rust/scripts/gate4.sh mut.patch <gate 1 command>
```

Left: the briefs' shared block (/scratch/w17-briefs/_common.txt) still says
to use a release build for selenium and to run gate 4 in its own target dir.
The coordinator should update it for new briefs.
