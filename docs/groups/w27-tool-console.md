# Wave 27 operator console

Slot 12, 2026-12-16 13:31–15:53 UTC. Inventory bf024810a58,
lockfile 09edd8ef589 and 7e675282f4c, implementation bda52c6e504.
One new crate, canvas-console (809 Rust implementation lines plus 66 test
lines). No web changes. Console Fallback( lines stayed at zero.
Of 30 inventoried operations, 0 had commands before and 30 have a command
now, with the limits below. The binary is opt-in. See its README.

- Reused canvas-db, flags, jobs and web-core callbacks and policy checks.
  Settings writes are public in the console library for the CLI worker.
- Two private copies of the slot seed, with gate_db row diffs, public schema
  dumps, JSON stdout and exit status. 19 read/idle cases, 4 job mutations
  and 19 additional cases matched after correcting report progress. Compared
  generated values by shape and token hash, allowing clock and UUID changes.
  Rails verified the reset password. A nonempty Rust scan matched Rails
  apart from progress updated_at. Populated reads and Redis deletes passed.
- 12 negative cases left rows unchanged. Four integration tests passed.
  Negating the user lookup ID returned null and failed the comparison.
  Evidence and separate gate scripts live in /scratch/wave27/tool-console.

Plugin writes toggle disabled and preserve encrypted data. Cache clearing
targets settings. Shard selection covers one ID lookup. Unlock clears the
Redis throttle only. Token issuance covers enabled, expiring application
keys without mandatory scopes. Job execution drains rust_queue only.
Report execution queues the Rails-compatible job and needs a worker.
Ruby program execution, other cache stores and plugin-specific validation
remain outside these commands. Build and commit queues dominated elapsed time.
