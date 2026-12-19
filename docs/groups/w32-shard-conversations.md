# w32 shard-conversations

Slot 7, Opus medium. The task: the cross-shard conversation diffs that
w32 shard-tail left (fc `conversations` 1, `conversations_local` 3,
"Rust never sends Conversation Created").

## Finding

There was no cross-shard gap. Shard-tail ran its fc gate on a worktree
based at `a3568e0d433`. That base does not contain W32 notifications'
`6ae043def24`, which moved the conversation broadcasts into
`web-core/src/routes/inbox/broadcast.rs` and added Conversation Created.
At head `39833eb9b80`, the unchanged binary passes both scenarios. The
shared broadcast code already covers the cross-shard path, so this
worker changed no code.

## Harness

`/scratch/wave32/shard-conversations/`:
- `fc/`: a copy of shard-tail's fc harness, with containers renamed
  `w32-shard-conversations-*` on the `--internal` network
  `w32-shard-conversations-net`.
- `run.sh`, `setup.sh`, `servers.sh`: the w31a inbox replay on slot 7.
- `jobs/`: the notifications worker's copy of the jobs gate, on the
  `--internal` network `w32-shard-conversations-jobs-net`
  (198.18.237.0/24).

Every gate compares Rails and Rust from the same restored snapshot.
Nothing reaches an external host.

## Result

Binary b0: head `39833eb9b80`, unchanged.

| Gate | shard-tail (b11) | Head b0 |
|---|---|---|
| fc conversations | 1 | 0 (2 runs) |
| fc conversations_local | 3 | 0 (2 runs) |
| fc files, notifications, stream_items | 0 | 0 |
| fc stream_items_post | 1 | 0 |
| w29 six domains | PASS | PASS |
| w31a inbox replay (slot 7) | - | 268/270 |
| jobs gate conversations, digest, digest_named | - | 3/3 PASS |

With `PRINT_TABLES`, `conversations_local` shows Rails writing 2
notification policies and 1 delayed job, and Rust writes the same rows.

In the inbox replay, `cc-context-recip` and `cc-observer` differ only in
participant order (Rails lists participant 7 before 6). These are the
order flakes listed in w32-notifications.md.

G4: a mutant that never sends Conversation Created
(`g4_mutation.diff`, `if false && cc_author ...` in `broadcast.rs`) fails
both scenarios on `notification_policies`: `conversations` rails=17
rust=16, `conversations_local` rails=18 rust=17. The mutant was reverted.

## Left

Nothing in this area. The inbox order flakes are Rails-unstable (heap
order) and are already recorded by w32-notifications.
