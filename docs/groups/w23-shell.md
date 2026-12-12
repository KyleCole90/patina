# Wave 23 shell, slot 18

| Landed | Change | Gate 1 HTTP and full row comparison |
|---|---|---|
| 9c2a95ffa13 | Release notes use site admin permissions before contextual 404s | 18 page and 12 unauthorized API matches, all native |
| 76f35a0aca6 | Mastery paths use the shared grading scheme resolver and request clock | 48 matches, 45 native, three logged-out discussion index redirects proxied |

Area `Fallback(` lines fell from 192 to 189 against d6b92e350f3. No unregistered routes in scope.
The cp22 captures had zero direct shell hits and two shared missing-login hits owned by courses and quizzes. Neither landed change addresses those two. No full cp22 rerun.
Rails and Rust both passed 873 examples in 38 files. Another 36 collaboration examples passed Rails only.
38 selected Rust tests passed. The gate 4 mutant changed the error report message in all eight media-download comparisons. The clean rebuild passed after bringing in the upstream parameter helper. Its paired comparison was stopped at wrap-up.

## Left at coordinator cutoff

- Shell, error pages, branding, navigation, gated actions and sessions compiled. The duplicate flash report was fixed locally and both flash cases matched. The final HTTP and spec reruns were incomplete. Rebuild after merging the newer module translations.
- Shared JWT, raw request and conference changes await their final comparisons. Memory-cached Rails and Rust agreed on the oEmbed replay rejection. Rails test NullStore accepts replays.
- Saved unlanded changes and their base revisions in `/scratch/wave23/shell/{shell,security,raw,bbb}.{patch,base}`. Check current upstream before resuming.
- Shell still needs context, locale, theme and tool handling. Auth owns request parsing and session gaps, files owns broken-link notification routing, LTI owns asset processor jobs. Release-note admin writes need DynamoDB support and crate approval. Page views need the external PV4 service.

| UTC start to cutoff | Ruby lines | Rust insertions landed | Delay |
|---|---|---|---|
| Dec 12 05:10–15:25 | Shared helpers across controllers | 73 | Shared build queue and overlapping edits |
