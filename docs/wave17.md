# Wave 17

Wave 16 ended with 8,692 `Fallback(` sites (10,720 at cp16) and the
check suite almost fully Rust-served. Area owners now remove only
10-50 sites each: what is left is one-off reasons the check suite
never reaches. Wave 17 therefore works by reason family across all
areas, not by area.

## Workers (slot)

| Worker | Slot | Family |
|---|---|---|
| write-safety3 | 1 | write-then-fallback (correctness first) |
| errors2 | 2 | error/401/login pages, last 404 copies |
| ids-a | 3 | non-numeric, 0~n and multi-shard ids |
| rows-locale | 4 | unreadable rows, locales |
| secrets-a | 5 | missing keys, Redis down (fault gate) |
| accounts-lazy | 6 | Account.default, flags |
| lti-b | 7 | LTI launches, dev keys, AGS |
| lti-routes | 9 | unregistered LTI/external tool routes |
| graphql-c | 10 | GraphQL discussion resolvers |
| graphql-d | 11 | other GraphQL one-offs |
| notify-b | 12 | broadcast notification families |
| params-a | 13 | complex params, model callbacks |
| timeparse-b | 14 | time zones, page layout guards |
| commit-queue | - | bisect failing stacks, disk check |

Briefs: /scratch/w17-briefs/<worker>.txt.

## Rules (in addition to wave16.md)

- A site the check suite never reaches still needs a gate-1
  case: seed the rows with rails runner and build the request.
- Reuse the wave 16 shared helpers; never write local copies.
- Build with the `gate` profile in one reused target dir, run
  selenium on it too, and run gate 4 with `rust/scripts/gate4.sh`
  (group-worker.md, Infrastructure and Gates).
- Workers delete their own target dirs and worktrees when done.
- Checkpoint 17 runs when wave 17 ends.
