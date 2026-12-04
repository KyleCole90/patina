# w17 commit-queue

Commit queue fixes in `rust/scripts/commit-paths.sh`.
No `Fallback(` sites touched (before = after).

## Changed (c39f0c7108d)

- A stack that fails its guard is split in halves; each
  half lands or splits again. One broken request in a stack
  of n costs about 2*log2(n) guard builds instead of n
  (fake-guard test: 8 requests, 1 bad: 7 builds; 2 bad: 11).
- Conflicts and empty changes found inside a failed stack
  are dropped and retried in the halves, not refused: a
  request that conflicted only with a broken request now
  lands (the old script refused both).
- Each request writes `pid` (pid and /proc start time). The
  lock holder deletes finished requests (ok/fail/nothing)
  whose requester is gone, and unfinished non-ready ones from
  dead requesters. Requests from before this change are
  deleted an hour after they finished. 78 had piled up.
- Requests are refused up front when the queue disk has
  under `COMMIT_MIN_FREE_GB` (default 20) GB free.

Installed in the shared checkout by temp file + `mv`, so
running instances kept the old inode.

## Tests

Throwaway repos with `COMMIT_QUEUE`, `COMMIT_LOCK` and a fake
`COMMIT_GUARD` that fails on a file containing BAD. The
scripts are in /scratch/wave17-leftovers/commit-queue/test
(run.sh, conflict.sh, sweep.sh).

## Left

- A ready request whose requester died still lands (as
  before); only its result dir is cleaned up afterwards.
- Pre-pid request dirs that never became ready are kept;
  none exist now.
