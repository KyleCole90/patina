# Wave 27 topic assignment mutations

Slot 2, base `8b588caee19`. The two GraphQL ops_w12_writes files and
web-graphql ops_wave10 had 1, 1 and 2 literal `Fallback(` sites. All now have zero.

- `6537da4f7c1` keeps Rails association order for checkpoint destruction.
- `c83341147bf` uses DestroyPlan on unlink, including rubric, mastery path,
  submission and tag callbacks. It restores old links, syncs a previous
  topic, handles group permissions and blueprint changes, detaches unsupported
  graded topics and handles checkpoint creation and deletion in one mutation.

## Verification

- Gate 1 used graphql/w22/probe.py against the w26 snapshot extended by
  w27/seed.rb and w27/topics.py. The baseline proxied 19/56. Rust now serves
  56/56 with matching HTTP, including outsiders and signed-out requests.
  Public rows matched in 52. Four expected 500s matched on category and
  message but error_reports differed on backtrace, team, header hash and host.
  These are the remaining differences in this batch.
- Gates 2 and 3 passed 236 examples in eight files in both modes. Rust
  served all 1,051 GraphQL calls. Gate 4 caught graded-ann and restore-detached
  returning 200 with wrong rows. Verified the original diff after reversion.
- Write safety flagged six unrelated web-core page paths and no changed code.
  No new crates. The commit guard checked route collisions and introspection.

| UTC start to code landing | Ruby group lines | Rust added / removed | Cost |
|---|---:|---:|---|
| Dec 16 03:21–06:39 | 30,855 GraphQL | 365 / 274 | Build queue, browser runs and commit guards |
