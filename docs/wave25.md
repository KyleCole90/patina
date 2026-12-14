# Wave 25

cp24 left 892 `Fallback(` sites (887 after the SAML landing), with 0
proxied requests in the check suite and 4 outside it. Wave 25 runs 14
Opus (medium) area owners on them, rebalanced from cp24's
remaining-sites table. Cross-area blockers now have explicit owners
(notifications, multi-shard, asset processors, conferences), and
external services are gated against fakes on each slot's network.

A separate SAML worker (slot 1, wave 24 brief) builds a pure-Rust
XML-DSig/XML-Enc checker; wave 25 stays out of SAML.

| Worker | Slot | Area |
|---|---:|---|
| courses-home | 2 | courses home page, tabs, roster, invitations, settings |
| courses-writes | 3 | course writes, extra actions, enrollments |
| auth-oidc | 4 | OIDC, CAS, OTP, pseudonyms |
| auth-ldap | 5 | LDAP, SNS/Vault, reCAPTCHA, oauth2 pages |
| assignments | 6 | assignments |
| files | 7 | files, file_store |
| discussions | 9 | discussions, user_content |
| graphql | 10 | graphql |
| notifications | 11 | notification passthroughs in every area |
| shell-dashboard | 12 | web/page, dashboard, multi-shard everywhere |
| api-users | 13 | web/api, users |
| lti | 14 | lti, asset processors, content items |
| calendar-groups | 15 | calendar, groups, eportfolios, conferences |
| other | 16 | accessibility, accounts, outcomes, submissions, gradebook, quizzes, rest |

Briefs: /scratch/w25-briefs/. Reports: rust/docs/groups/w25-*.md.
Checkpoint 25 follows when all are done.
