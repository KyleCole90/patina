# Wave 34 blueprint import and asset maps

Commit `09f833da92f`. The base was `70d82ce3869`. Slot 9 used separate
internal networks for jobs32 and the two PostgreSQL servers.

| Gate | Before | After |
| --- | --- | --- |
| cp32_bp_checkpoint, 68 tables plus Redis and fakes | 9 mismatched fields in 2 tables | 0 stable differences |
| Remote child assignment and page lists | 4 extra flag occurrences | 0 |
| Local mixed blueprint sync | 0 stable differences | 0 |
| Remote source to local asset map | 1 HTTP difference, 6 missing values | 0 HTTP or DB differences |
| G4 with the source shard fixed at 1 | 0 differences | 1 HTTP difference, same 6 missing values |
| Write safety | 0 | 0 |

## Checkpoint

The importer now records SubAssignment 6 and 7 before parent 5.
Their child tags precede DiscussionTopic 4. The job replay used the same
seeded job snapshot throughout. Raw two-run comparisons can flag the
order of student submission inserts and export size when two Rails runs
happen to agree. Twelve Rails runs produced both orders and varying path
lengths. The existing comparator with Rails samples exhibiting both
variations passed for all six Rust runs. A separate check paired the
two due dates with their assignment IDs, checked both submission
versions, checked each export's size and MD5 against the row, and
compared parsed export JSON after replacing its temporary directory.

The unmodified jobs32 gate passed directly before and after rebasing
on `ab06fb8b7ba` (1/1). The first merged replay flagged four extra
bytes from the temporary path. The next passed without adjustments.

## Shard replays

The Rails assignment and page list controllers leave the course shard
before loading restrictions. The SQL logs show a lookup on public with
the global child ID. Rust now uses the login pool for that lookup.
The mixed fixture reuses wave 33's home-shard job setup. Each of the two
syncs matched 9/9 HTTP responses and both databases after verification.
Each raw replay still reports one generated assignment UUID and its
signed parameter, the corresponding assignment row and export metadata.
The verifier checks the UUID against the row and decoded token claims,
compares the remaining claims and header, and checks export size, MD5
and JSON as above. It does not verify token signatures.

The asset-map gate uses a local decoy assignment with the same ID as the
remote source. It checks anonymous, student and admin GETs (401, 403,
200) and both DB snapshots. Run from the isolated two-server harness
directory with its seed and two origins as positional arguments to
`rust/scripts/blueprint_asset_map.py`. The seed directory must contain
the configured `two_server_w31.py` from the wave 33 blueprint harness.
The gate covers the mapping API shared with import-time generation.
It does not exercise a live Quizzes 2 service.

Evidence lives under `/scratch/wave34/importer-blueprint-2/` in
`jobs/`, `check.py`, the replay logs and snapshots. No spec edits.

## Suite and remaining work

Before the rebase, Rails, Rust with normal jobs, and Rust with Rust-only
jobs each passed the same 98 examples across all 16 blueprint files,
matching wave 33. Slot 9 batched the files into one RSpec invocation per
mode. The final jobs audit found no delayed or failed jobs. The merged
build passed the checkpoint, asset map and both mixed replays. The
mutation was reverted and the clean binary passed again. No assigned
differences remain. The earlier wave's untouched remote test-mode
queue failure is separate from these home-shard runs.
