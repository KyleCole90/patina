# Wave 20: landing after the power cut

The power cut at 01:30 on Dec 9 stopped work that had passed its gates in a
worker's worktree but had not reached rust-port. This worker ported nothing
new. For each item, it took the worker's changes against the worker's own
HEAD, merged them onto rust-port, ran the commit guard's `table_tests` build,
ran `write-safety/check.py` (0 every time) and committed them through
`commit-paths.sh`.

## Landed

| item | SHA | merge notes |
|---|---|---|
| auth-jwt: mock_lti | f3450420061 | HEAD's no-key branch was `Fallback::nil_method`; took the worker's 500 page |
| accounts-shell: page nav | 4d1b2122a68 | kept HEAD's `large_roster` and `dashboard_url` beside the worker's code; removed a dead, shadowed `user_context` binding (see w20-accounts-shell.md) |
| calendar-notify: b | e9e2e910a55 | the 00:31 guard failure: `date_details.rs` (a523a8e831e) called `plan_assignment` without the worker's new `now`; added it |
| quizzes: 1 | 55ab59ee516 | `ErrorAt` keeps `no_badge` and gains `legacy_math`; the files.rs edit was dropped (HEAD uses `..Default::default()`) |
| quizzes: 3 | d8f196b087a | clean |
| users: c3, c5, c7-c13 | 632ce162bf5 | one commit, because only the final tree survived; kept HEAD's MCC cache job (0db8dec0e85) over the worker's copy |

The accounts-shell `4-legal` request was not landed: it duplicates
2e4e25e648f. The users c14 rewrap and the corrected reports land with this
document.

Quizzes gate 4 ran after d8f196b087a on slot 15, using `gate4.sh` with
`/scratch/wave20/quizzes/mutation.patch` (a mutant bank title).
`run.sh banks`: the real binary was 61 of 61 identical and the mutant 51 of
61. No other merge changed logic, so no worker's gate 1 was rerun.

## Counts

`Fallback(` on rust-port, before f3450420061 and after 632ce162bf5:

| area | before | after |
|---|---|---|
| `routes/lti/launches.rs` | 89 | 89 (the removed site was `Fallback::nil_method`) |
| `page/` | 170 | 169 |
| calendar routes | 227 | 218 |
| `notifications.rs` | 23 | 21 |
| `groups_collab/conf_writes.rs` | 41 | 40 |
| quizzes (`routes/quizzes*`, `quizzes_store.rs`) | 352 | 348 |
| users (`routes/users*`, `users_rows.rs`) | 368 | 358 |
| `routes/dashboard`, `gated.rs` | 135, 5 | 135, 5 |
| all `rust/crates` | 6747 | 6720 |

## Left

- accounts-shell: on a page whose only context is `context_asset:
  user_<id>`, the global nav shows the root's tools, not the viewer's.
  Owner: page shell.
- Proxied counts were not rerun: no cp19 or check-suite run was made after
  these landed. The next checkpoint covers it.
