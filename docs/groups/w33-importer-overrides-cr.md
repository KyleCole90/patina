# Assignment overrides and Mastery Paths in course migration

Implementation e10439be63e, gated from 62ca8860eb6. The baseline
used the cp32-fix-rust server with Rust-only job draining.

| Check | Before | After |
|---|---:|---:|
| Copy, differing override and rule tables | 5 | 0 |
| CC import of Rails export, differing override and rule tables | 5 | 0 |
| Full DB diff, copy | 13 | 3 |
| Full DB diff, CC import | 15 | 5 |
| HTTP differences, copy | 3/9 | 2/9 |
| HTTP differences, CC import | 3/8 | 3/8 |
| Full and selective CC export, differing package entries | unmeasured | 0 |
| G4, differing override and rule tables | 0 clean | 5 mutated |

## Gates

The wave 32 two-server CC gate restored both databases from the same
seed and drained Rails and Rust workers at the same frozen time on an
internal network. Logs and row snapshots are in
`/scratch/wave33/importer-overrides-cr/`. The new seed and gate scripts
are `seed_cc.rb`, `cc_gate.py`, `custom_gate.py`, `invalid_gate.py`,
`repeat_gate.py` and `two_server_w31.py`.

- Both exports matched Rails entry for entry. The source included a
  section, group, course, ADHOC and two kinds of Noop overrides.
  Rails exports only active Noops. No QTI converter was installed, so
  neither side imported the seed's practice quiz.
- Copy and CC import of either package added 3 assignment overrides
  (including a wiki page), 1 rule, 2 ranges, 3 sets and 4 associations.
  All columns matched, including dates, positions, IDs, versions and
  root accounts. The due-date reminder matched too.
- CC XML with concrete destination sets imported 7 overrides. A Group
  override on a new assignment gave the Rails warning and 6 overrides.
  Reimport refreshed the existing Group override, reused the rule,
  soft-deleted its old children and restored the new hierarchy. All
  five tables matched in each run.
- The G4 job binary ignored both package keys. Copy lost all 13 rows
  across the five tables. The clean source was restored before rebuilding.
- `conditional_release_spec.rb` gave 16 examples, 0 failures and
  2 pending in each of stock, external Rails and Rust jobs-only.
  The write-safety check found 0 fallbacks after writes.

## Remaining differences

The full DB comparison still reports generated assignment LTI UUIDs,
attachment checksums and generated archive sizes, and one dated
AssignmentOverride version whose YAML reuses the UTC zone anchor
where Rails creates a second identical zone. Its decoded values agree.
The LTI UUID and the signed parameters containing it differ in the
assignment and page HTTP responses. CC import also lacks source-course
metadata and two course audit rows on this build. The files worker
owns source-course detection. The extended existing-assignment cases
also show an extra assignment group and references to that group.
Those are assignment groups, separate from the group category used
to validate overrides. They affect the full comparison without changing
the override or rule rows.
