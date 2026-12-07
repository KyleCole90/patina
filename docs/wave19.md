# Wave 19

Checkpoint 18 (cp18.md) left 6,903 `Fallback(` sites, 37 proxied
requests in the check suite and 487 in the 107 files outside it.
Wave 18's workers each listed what they left and why; wave 19
works from those lists, plus the bugs they found and the tooling
that slowed them down.

## Workers (slot)

| Worker | Slot | Family |
|---|---|---|
| cp18-tail | 1 | the 37 check-suite proxied requests |
| lti-reg-writes | 2 | LTI registration and control writes |
| respondus | 3 | Respondus SOAP endpoint |
| fixups | 4 | Rust bugs wave 18 found |
| tooling | 5 | commit-paths exit code, DB diff, policy oracle |
| helpers-b | 6 | helper patterns wave 18 left |
| graphql-e | 7 | GraphQL leftovers, legacyNode |
| html-b | 9 | user content rewrite, mentions, templates |
| time-c | 10 | zone guards, quizzes, notifications |
| sentinels-c | 11 | explicit 404s, exact error messages |
| params-b | 12 | bookmark pagination, collation, 500s |
| notify-c | 13 | broadcast notifications |

All workers run Opus at medium. Briefs: /scratch/w19-briefs/.
Rules: wave17.md, plus each worker re-reads the Rails action
before changing a site. Checkpoint 19 runs when the wave ends.
