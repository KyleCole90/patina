# Wave 28 web-core request handling

175c6955836 and 4a1e6dc1555 cut direct web-core forward_parts calls from 20
to one. Initial route coverage found 2,783 exact matches and 69 parameter
matches. The 21-file Rust run passed 1,839/1,840 and the last passed on rerun.

225295e1074 removes the last page::finish handoff and upstream routing for
unknown paths and methods. Rust handles static files, gradebook2 redirects,
normalized paths, scoped includes, single logout and void sessions. Verified
JWTs select user shards through Shards::including. No new dependencies.
041d0151a03 supplied typed serializer errors. Literal web-core Fallback(
lines went from two to one, the type definition. Direct calls went to zero.

- The instrumented 613-example sample had zero finish handoffs. Direct
  probes reached scoped tokens, session invalidation and foreign JWTs.
- HTTP and public-schema row comparisons passed 23 original and 42 extended
  cases plus three with a second shard (local, foreign and masquerading JWTs).
  Rust served all 68, including enabled Respondus and pre-context API errors.
- Auth, courses, files and quiz uploads passed 613/613 both ways. Rust
  served 747 tagged requests. Gate 4 caught 206 changed to 200 on a range
  request. Write safety found zero exits after writes.
- Unsigned large multipart and whitespace-padded JSON matched beyond the
  buffer limits. Signed uploads over 64 MiB and API parameter data over
  32 MiB can still return 413. Static files support single ranges. No direct
  probes for InstAccess remote masquerade or serializer invariant failures.

Dec 16 19:32 to Dec 17 01:32 UTC, shared middleware, +414 / -177 Rust lines.
Most time went to queued rebuilds, shared changes and two-mode specs.
