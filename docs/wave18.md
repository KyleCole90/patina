# Wave 18

Wave 17 ended at 7,803 `Fallback(` sites after the w17 pilot
landed. Two measurements now steer the work:

- Triage (/scratch/triage/all.tsv): feature 4,818, sentinel 1,215,
  helper 1,185, deliberate 333, unreachable 219, after-write 88.
  Helper tags held up in a spot-check; sentinel tags were wrong
  half the time, so every sentinel needs a Rails re-read.
- Proxied count (groups/w17-proxied-count.md): outside the check
  suite, real spec traffic hits at most 146 sites, mostly LTI.

Wave 18 ports the hit sites first, then the helper families,
then the sentinels. Workers run Opus at medium: the w17 pilot
showed it writes fewer bugs than Gemini on porting work.

## Workers (slot)

| Worker | Slot | Family |
|---|---|---|
| lti-gates | 1 | LTI gate table, registrations, context_search |
| lti-hits | 2 | grade passback, tool placements, LTI helpers |
| hits-auth | 3 | login providers, OIDC callback, other hits |
| graphql-args | 4 | variable coercion, relay/legacy ids |
| session-cookies | 5 | session keys, cookies, flash |
| html-content | 6 | sanitizer, user content rewrite, templates |
| time-yaml | 7 | time parsing, zones, YAML |
| params-pages | 9 | params, formats, feeds, pagination |
| helpers-misc | 10 | remaining helper patterns (3+ sites) |
| sentinels-a | 11 | sentinel and unreachable tags, first half |
| sentinels-b | 12 | sentinel and unreachable tags, second half |
| grafts | 13 | useful pieces of branch pilot-gemini |

Briefs: /scratch/w18-briefs/<worker>.txt, site lists in
/scratch/w18-briefs/sites/. Rules: wave17.md, plus read the
Rails action before changing any triaged site.

Checkpoint 18 runs when wave 18 ends.
