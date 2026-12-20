# Wave 33 Turnitin fixers (slot 15)

The cp32 remaining-work row was stale. 8b947e61cb6 already ran
the six legacy fixers and their Success/Error notifications.
1b81adb3510 supplied the TLS fake and tests. 43f0ad0f7e7 fixes
selection of submissions and strengthens the request comparison.

| Rails vs Rust | Before | After |
|---|---:|---:|
| Existing legacy cases | 6/7 | 7/7 |
| LTI attachment cases | 2/2 | 2/2 |
| Delayed pending and shard cases | 0/2 | 2/2 |
| Total | 8/11 | 11/11 |
| G4 with a changed notification subject | 1/1 clean | 0/1 mutant |

The baseline used the saved wave 32 page-parity-2 server containing
the original fixers. The final server was built at 82c6d132442 with
the fix. The merged harness at 62ca8860eb6 passed all 11 again.
Each case restored one snapshot for two Rails drains and one Rust
drain. The gate compared public rows, job outcomes, Redis keys,
SMTP mail and fake requests on an internal Docker network. The
two LTI baseline cases were reseeded after correcting the private
fake address. Logs are in /scratch/wave33/tii-fake/ (before.log,
before-lti.log, after.log, rebased.log and mutant.log).

- Pending jobs previously used a two-month default and a moving
  cutoff. Decode both saved ActiveSupport::TimeWithZone values.
  The delayed case now skips the stale submission and the too-recent
  status check, with zero child jobs and a zero-count notification.
- A shard job selects assignments at its original cutoff. The nested
  assignment fixers use their own cutoff at execution. The delayed
  case repairs both rows of one assignment and leaves another alone.
- ExpiredAccountFixer queued submission 5 before 4 on this snapshot.
  Removing Rust's extra ID sort preserves the Rails query order.
  Neither query guarantees a total order across different DB plans.
- The fake retains legacy md5 values. The gate compares Turnitin
  requests in sequence and propagates fake state/reset failures.
  All 14 requests matched, including update then create and the
  API error case. G4 changed TurnItInFixer to TurnItInFixrX in a
  separate binary and failed the MD5 case on mail.

Only attachments.filename differed between Rails runs. The three
stored files referenced by the rows had identical SHA-256 hashes.
The gate normalizes mail transport metadata and error backtraces.
Write-safety found zero fallbacks after writes. No requested fixer
remains open. No live service was contacted.
