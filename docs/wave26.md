# Wave 26

cp25 left 609 `Fallback(` sites, with 0 proxied requests in and out
of the check suite. Wave 26 runs 14 GPT Astra 6.3 (medium) area
owners on them, rebalanced from cp25's remaining-sites table:
assignments and files are split in two, and fakes for the remaining
external services (Canvadocs, InstFS, Bedrock, S3, pv4, Google Drive,
JOSE, PNS) are built by the owning areas and shared under
rust/scripts/fakes/.

| Worker | Slot | Area |
|---|---:|---|
| assignments-api | 1 | assignments create/update API, Assignment#save |
| assignments-pages | 2 | the rest of routes/assignments |
| courses-home | 3 | courses home page, tabs, roster, misc |
| courses-writes | 4 | course writes, extra actions, enrollments |
| files-services | 5 | file_store and files external services |
| files-core | 6 | the rest of routes/files |
| graphql | 7 | graphql |
| auth | 9 | auth, pseudonyms, SAML |
| discussions | 10 | discussions, user_content, k5_subject |
| shell-dashboard | 11 | web/page, dashboard, chrome, multi-shard |
| api-users | 12 | web/api, users |
| lti | 13 | lti, asset processors, content items |
| calendar-groups | 14 | calendar, groups, eportfolios, conferences |
| other | 15 | submissions, gradebook, notifications, rest |

Briefs: /scratch/w26-briefs/. Reports: rust/docs/groups/w26-*.md.
Checkpoint 26 follows when all are done.
