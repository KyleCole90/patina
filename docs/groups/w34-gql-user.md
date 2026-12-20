# Wave 34 GraphQL user reads

`2c4ff26821d` resolves nested user selections, including inbox participants,
address book contexts and observers, group membership timestamps and
associations, and visible differentiation tag memberships. Observer
lookups share the inbox operation's recipient normalization. A context
edge with a missing non-null cursor yields an indexed error and null edge.
Course progression and peer review status have no enclosing course or
assignment on a direct user read. The stock analytics loader returns nil.

The final build uses the comment bank, discussion and submission
resolvers from 0c0949bb47f. The baseline was 70d82ce3869. The coverage
gain below includes both commits.

## Slot 5 results

| Gate | Before | After |
|---|---:|---:|
| Generated user reads | 319/595 | 595/595 |
| Rust 5xx where Rails answers | 276 | 0 |
| Populated inbox and membership cases in w34/user.py | 0/10 | 10/10 |
| UI document forms | 271/271 | 271/271 |
| cp33 sets A through D | 4199/4205 | 4199/4205 |
| Fallback sites after a write | 0 | 0 |

Used cp33 covfix/full set C with the generator filtered by the 119
Type.field pairs whose query starts with user. Rails and Rust each
started from that snapshot on an internal network. Each role matched
119/119. All 189 selections where Rails returned the key matched.
No public table differed after the runner's standard masks. This was
a read gate with no external sends. The mutation control shifted the
membership group ID by one and dropped the result to 592/595, with
differences for admin, teacher and student. The mutation was reverted.

The full replay and mutation control preceded the rebase. After the
rebase, the generated gate, w34/user (10), w33/inbox_nodes (10),
w33/people (63), w34/assignment (24) and write safety all passed again.

## Remaining differences

No open differences in the requested user reads. Matching null parents
do not exercise nested data that requires a course, assignment or
analytics plugin. The full replay retained four cp33 inbox ordering
differences. Two course submission order differences replaced cp33's
notification and discussion write differences. Both submission cases
matched on isolated replay with both binaries. The gradebook repeat
differed only in enrollment order and matched 82/82 with enrollments
and submissions clustered by primary key. Two matching read responses
lacked a Rust log marker on the full pass and both were confirmed
Rust-served on isolated replay. No order masks or spec changes were added.
