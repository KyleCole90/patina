# Wave 26 discussions

The assigned paths had 36 literal `Fallback(` sites at `4a8bbeffaa5`. The
discussion routes had 34, the K5 subject route had one and web user
content had one. All three counts are now zero.

## Changes

- `8caa47e2ae1` adds the parity runner and fixtures, including a private
  Bedrock endpoint, Vault FileClient and encrypted Rails credentials.
- `c3dc2abd9b4` handles public pages, observer override dates, graded
  group edit data and the K5 subject announcement's HTML.
- `3baed48b7d3` resolves both summary credential sources and touches
  the assignment group and course when enabling a graded summary.
- `3d127996973` rewrites file links and equation images, including
  shard-relative IDs and escaped binary URL parameters. The symbol data
  comes from Canvas's Ritex gem via `scripts/w26-discussions/symbols.rb`.
- `7ba211e33d4` checks group permissions on announcements, filters graded
  recipients and resolves default policies after child-topic broadcasts.
- `a0be0663802` updates graded submissions and checkpoint versions on replies.
  It shares checkpoint planning with GraphQL and reuses the file route's
  media callback. The local upload path invokes ImageMagick to make a
  thumbnail. Production schedules the Ruby thumbnail job.
- `66df71fe822` syncs nested assignments, old links, groups, sections and dates,
  removes attachments, duplicates graded topics and handles publishing
  notifications. Uses the assignment changes in `4df21035d2b`.

## Verification

- Gate 1 uses `scripts/w26-discussions/run.sh` with `pages` (15),
  `equations` (3), `entries` (12), `topics` (36) and `extra` (14).
  `summary.sh` runs three cases with each credential source. Checks
  compare HTTP, all public tables and the serving side via `served.py`.
  Both credential paths reached the fake and produced eight signed
  requests. The additional fixture covers group and graded notifications,
  restore, attachment removal and URI errors. One availability run assigned two
  unsubmitted rows in the opposite order on Rails. The other Rails
  snapshots and two reruns with no change to the masks agreed with Rust.
  The runner masks generated LTI identifiers and summary duration, and
  normalizes K5 comments and whitespace.
- Gate 2 ran 53 check-suite files (1,551 examples) in both modes. Both
  passed. The Rust logs recorded 17,478 requests and no proxy hits.
  The 14-file rerun passed 572 examples with 2,918 native requests. The
  next rerun covered the topic API, duplication and reply attachment
  files (259 examples, 461 native requests). After merging assignment
  and notification changes the 62 entries, topics and extra cases and
  the same 259 examples passed again. After the file callback merge in
  `c08242b9a06`, the 12 entry cases and 14 examples across three files
  passed with no proxy hits.
- Gate 4 changed the reply threshold from `>=` to `>`. The second reply
  still returned 201 but the row comparison caught missing submission
  states, versions and a job. The script reverted the mutation, and
  the clean server passed the same case.
- Write-safety matched each base (77 existing findings at the last
  comparison). No new crates.
- The first credential bind mounts created empty files in the shared
  checkout. Removed those two files and changed the harness to bind
  the credentials directory. Both Rails credential tests passed again.

## Scope and remaining risks

The final gate cases all ran natively. Ritex support covers the symbol table,
arithmetic, scripts, common functions, accents and simple arrays. Custom
macros and advanced array options are unverified. Unrecognized expressions
retain the source image without synthesized MathML. ImageMagick must be
available for local image processing. External services were tested with
the slot fake. The assignment worker owns remaining assignment API
guards, including complex saves with assignment notifications.

## Cost

| Measure | Result |
|---|---|
| UTC | 2026-12-14 18:29 to 2026-12-15 09:35 |
| Ruby and ERB group size | 9,980 raw lines, 6,515 code lines |
| Rust lines across commits | 1,107 added, 630 removed |

The largest waits were the shared build slots, the commit guard and
rebuilds after integrating concurrent changes to assignments, files and
notification delivery. Logs are in `/scratch/wave26/discussions/`.
