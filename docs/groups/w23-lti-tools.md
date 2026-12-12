# Wave 23 LTI tools and developer keys

Slot 4, base `d6b92e350f3`. Owned `routes/dev_keys*` and `routes/lti*` outside lti-reg and lti-launch. Direct `Fallback(` sites fell from **221 to 25**. No missing route registrations or owned cp22 proxies. The cp22 missing OIDC URL was in lti-launch. Both Rust suite runs logged 957 requests and zero proxies.

## Changes

- `3f49fb25bf2` shares API parameter conversion, OAuth report metadata and authenticated Canvas HTTP calls.
- `5618f957795` shares attachment storage, grading periods and assignment callbacks.
- `27bb3163227` shares deployment preparation, overlay lookup and cache invalidation.
- `cf6b7f8393b` expands roster variables through launch code with a restricted set of fields.
- `4a463c3cb8d` shares submission streams, key revocation callbacks and page errors.
- `d387c95ede9` handles key validation and scopes, registration overlays, external tool installation, XML, updates and deletion, AGS writes, POX passback, OAuth membership, NRPS, LTI 2 services, assets, reports, settings, TII and migration progress. The dispatcher, serializers, database signatures and callers change together. Includes comparison fixtures.

## Verification

- Gate 1 matched HTTP and full changed rows in 526 of 527 cases, including guests and authorization failures. Withdrew the one failing branch and its fixture before submission. No rerun after withdrawal under the coordinator's wrap-up instruction.
- Gate 2 passed 189/189 in both modes across 19 check-suite files. Rust passed twice.
- Gate 4 caught a broken URI scheme in both the response and developer key row. Reverted and rebuilt.
- Write safety reported three pre-existing findings in bookmarks and none in changed files.

## Left at wrap-up

- The no-points POX path without a submission stays with Rails before any write. Version YAML did not share the timestamp object. The precision fix was queued and cancelled before compilation. The draft and reproducer are in `/scratch/wave23/lti-tools/prewrap.tgz`.
- lti-launch owns group, account and message launches, primary resource migration and module links. Tool matching ties, inline content upgrades and AGS migration still need its helpers. Registration return and missing records work.
- Assignments owns linked submittable and peer-review callbacks. Grading owns the remaining grade prechecks. Quizzes owns versioned submissions.
- Shared dependencies include non-ASCII Ruby URI normalization and public JWK validation, uncommon JWT variants, ICU contractions, dates outside chrono, cross-shard lookups, Rails logout cache, configured subscription forwarding and SQS notifications. POX recovery still needs libxml2 for other encodings and broken XML. No new dependencies.

Authenticated course tool proxy registration still goes to Rails. The commit guard passed after the launch and registration merges and a test borrow fix. HTTP gates preceded those merges.

## Cost

| UTC window | Ruby group lines | Rust added | Rust removed |
|---|---|---|---|
| 2026-12-12 05:09 to 16:27 | LTI 14,106 and dev-keys 2,008 (whole groups) | 4809 | 2205 |

Build slots and concurrent merges accounted for most waiting.
