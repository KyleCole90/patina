# Bench results: rails-slo-rerun 20261221T070206Z

**Verdict: VALID**

Startup: 37.00 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus16-warmup (warmup) | 2344 | 77.5 | 41.6 | 576.0 | 1019.5 | 0 | 13.91 | 1.28 | 0.08 | 0.05 | 25 | 1094, 1049 | 23313 | valid |
| vus16-1 | 13038 | 108.3 | 26.3 | 450.8 | 520.1 | 0 | 14.18 | 1.27 | 0.09 | 0.07 | 25 | 1127, 1095 | 25594 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 16 | 1 | 108.3 [108.3-108.3] | 26.3 [26.3-26.3] | 450.8 [450.8-450.8] | 520.1 [520.1-520.1] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 16 users |
|---|---|
| release_notes_unread | 16.7 / 21.9 / 36.3, 2464 |
| graphql_get_assignments | 415.3 / 509.0 / 849.5, 2457 |
| conversations_unread | 16.4 / 21.5 / 32.9, 2078 |
| content_shares_unread | 21.0 / 27.7 / 42.3, 1662 |
| planner_items | 29.3 / 238.0 / 321.8, 723 |
| calendar_events | 334.9 / 403.2 / 646.6, 676 |
| course_sections | 23.5 / 33.6 / 86.7, 431 |
| assignment_groups | 311.1 / 400.0 / 612.9, 335 |
| course_users | 238.0 / 326.0 / 550.1, 302 |
| gradebook | 119.9 / 218.1 / 343.1, 260 |
| modules_page | 131.0 / 393.6 / 763.8, 266 |
| gradebook_submissions | 265.9 / 363.8 / 463.7, 232 |
| dashboard | 96.1 / 137.3 / 196.6, 198 |
| dashboard_cards | 43.7 / 74.4 / 123.0, 163 |
| course_home | 170.2 / 351.6 / 539.7, 148 |
| assignment_page | 203.6 / 315.8 / 480.4, 90 |
| discussion_page | 142.9 / 336.3 / 486.4, 100 |
| modules_api | 123.7 / 178.2 / 228.1, 80 |
| pages_api | 62.8 / 93.1 / 178.4, 79 |
| create_discussion_entry | 112.9 / 161.4 / 183.1, 88 |
| assignments_index | 117.4 / 194.5 / 215.4, 65 |
| grade_submission | 173.3 / 277.1 / 456.0, 49 |
| course_enrollments | 362.6 / 452.1 / 469.9, 29 |
| account_users | 114.5 / 206.1 / 315.7, 32 |
| discussion_topics_api | 133.0 / 177.5 / 239.5, 31 |
