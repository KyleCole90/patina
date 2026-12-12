# Wave 23 quizzes, Respondus and polls

Wrap-up stopped the worker before the gates finished. No
implementation commits landed. Base d6b92e350f3, shared changes
merged through a9aa8c831af. This report is the only submission.

| Route group | Initial Fallback( | Landed | Ungated draft |
| --- | ---: | ---: | ---: |
| quizzes | 101 | 101 | 4 |
| respondus | 48 | 48 | 3 |
| polls_ai | 16 | 16 | 0 |
| Total | 165 | 165 | 7 |

No unregistered area routes. The cp22 counts remain unchanged at
0 in cp22-rust and 1 in cp22-proxied. The latter was the anonymous
quiz page in spec/integration/public_access_spec.rb[1:2]. Build 6
served that page in Rust and passed the spec and 64 quiz Selenium
examples. The pilot recorded 616 Rust requests and zero proxies.
Respondus failed the same three examples as Rails at 266, 337
and 371 in respondus_endpoint_spec.rb.

## Resume

The local directory /scratch/wave23/quizzes holds ungated.patch
against a9aa8c831af, grouped path lists, LOG.md and gate logs.
shell-local-only.patch was a test dependency for AMS and native
New Quizzes navigation. Use the shell owner's changes when ready.
Reconcile shared files with rust-port before rebuilding.

All draft work remains to land. It covers guest access, preview,
taking and editing quizzes, question banks, math, grading, regrades,
outcomes, reports, ZIPs, assignment links and versions, native
launches, Respondus SOAP and account flows, AI conversations and
Smart Search. Build 6 passed all 25 public HTTP and DB cases,
117 SOAP flows, 21 AI cases and 17 configured service cases.
Other comparisons still differed, including assignment callback
order, dates, error layouts, launch signatures, legacy password
upgrades and Smart Search. See g1b6.log and b6 for exact cases.
Build 7 failed on asset_table visibility and a moved AMS context.
Both fixes are in the draft or upstream. Build 8 was cancelled
in the queue. Rebuild and rerun Gate 1. Gate 2 external covered
110 files, 2882 examples, including two flakes passing reruns.
The full Rust run and Gate 4 mutation are still required.
Write safety reported only the three baseline bookmarks warnings.

The draft still depends on auth for stringprep normalization and
both LDAP provider paths, grading for quiz grade guards and paced
module deletion, assignments for deletion with other submittables,
and approval for an Onigmo-compatible regular expression engine
for imported blank names. No dependencies were added.
