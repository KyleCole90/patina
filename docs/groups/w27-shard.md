# Wave 27 foreign account reads

7cae4f7ac4d removed ANOTHER_SHARD. The 38 touched paths went from one `Fallback(` to zero.
Authentication stays on the login shard. Decoded request IDs select registered Switchman schemas.
canvas-db gives scoped connections temporary read views over public and selected model tables.
Foreign primary keys stay global through API find, policy, account and course serializers.
References back to the login shard become local. A matching local user ID cannot confer a remote grant.
Roles pagination uses Switchman's shard-relative URL. Course lists respect associated shards.

## Verification

- Slot 4, w25-shell-dashboard shard seed plus w27-shard seed and diff. Both roots have local ID 1.
  The local admin gets no access from a colliding remote admin ID. A real grant via a user shadow works.
  Account show, settings, subaccounts, courses, roles, permissions and course show included logged-out,
  missing and denied cases. cp26 proxied 33/36. All 36 now served by Rust with identical status,
  selected headers, JSON and full row snapshots for public and canvas_test_shard_1.
- 53 check-suite files, 1,973 examples. Rails passed all. Rust passed 1,972 initially with zero proxies.
  Course settings counted four broken links instead of three. The full file passed 54/54 in both reruns.
- Gate 4 caught the numeric roles pagination URL mutation. Nested-ID unit test and write-safety passed.
  After the concurrent serializer merge, rebuilt and repeated the two-schema gate.

No assigned fallback remains. This covers reads on schemas in one PostgreSQL database.
Separate database servers and general cross-shard writes are outside this read path.

| UTC on Dec 16 | Ruby route lines | Rust lines added | Main delays |
| --- | --- | --- | --- |
| 03:21–08:18 | shared routing, no route group | 609 | serial slot runs and concurrent edits |
