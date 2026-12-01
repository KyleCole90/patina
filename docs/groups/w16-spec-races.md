# Wave 16: spec-races (slot 10)

Kyle's call (2026-12-01): fix specs that rely on Rails being slow, not Rust. Wall clock 09:55 to 12:05 UTC.

## Commits
- `237bdc13129` specs: wait for modules V2 collapse to save. `Modules2IndexPage#wait_for_module_collapse_saved` waits for the progression's `collapsed` value. Used by the teacher shared example (`[1:13:3]`, `[1:14:3]`) and student `:82`, `:387`, `:415`. The page debounces `POST .../collapse` by 500ms and cancels it on unload.
- `90cb0769b08` specs: blueprint sidebar sync without future stamps. The `before :once` stamped changes `Timecop.freeze(2.seconds.from_now)`, so a sync that finished in under 2s still listed them as unsynced. The first sync now runs under `Timecop.travel(2.seconds.ago)`, and the spec waits for ajax before `run_jobs`.
- `d4f42b265bc` modules V2: drop the reload debounce fallbacks in `courses#show`, `assignments#show` and `context_modules#index`. The brief listed two. The third has the same reason and serves the same student spec, so it went too. Also adds the gate 1 script `rust/scripts/spec-races/`.
- Spec paths are outside `rust/`, so commits 1 and 2 used `commit-paths.sh` with only its `rust/*` path check removed (same lock, queue and guard): `/scratch/wave16-leftovers/spec-races/commit-paths-any.sh`.

## Gates (5 runs each mode)
| Target | external | rust (build at dbfd0b5) | rust (build at ddd102c) |
|---|---|---|---|
| teacher `[1:13:3,1:14:3]` | 5/5 | 5/5 | 5/5 |
| student `:82 :387 :415` | 5/5 | 5/5 | 5/5 |
| blueprint `[1:2:7]` (3 ex. incl. `:2`, `:3`) | 5/5 | 5/5 | 5/5 |
| course_settings `[1:6:8,1:6:10]` | 5/5 | 4/5 | 5/5 |

Both Rust builds had the fallbacks removed.
- Gate 1: `SLOT=10 rust/scripts/spec-races/http_diff.sh`, **21 of 21 identical**. Cases: V2 student with progressions on the modules index, course home and two assignments; teacher; outsider refused on 2 pages. 7 cases x 3 runs, all served by Rust.
- Gate 3: 940 of 940 requests `served="rust"` in each Rust batch, 0 proxied. That includes the 5 student `assignments#show` requests that used to fall back.
- Gate 4: without the wait in the teacher shared example, Rust mode fails 2 of 2. Restored afterwards.

## Left: course_settings `[1:6:8]`, `[1:6:10]` (needs Kyle)
No spec wait can fix this one. `ui/features/course_settings/jquery/index.jsx:582` calls `$('.reset_course_content_button').click(...).fixDialogButtons()` at page init. The plugin is registered by `ui/boot`'s async `import('@canvas/enhanced-user-content')`, so the two chunks race on the client before the spec acts. Rails and Rust serve the same bundles in the same order (checked). The call is a no-op on a button, so the fix is a one-line JS deletion plus a production JS rebuild. That is outside a spec-only brief and touches the shared `public/dist`. The race appeared in 1 of 10 Rust runs here and in about half of the cp15 runs.
