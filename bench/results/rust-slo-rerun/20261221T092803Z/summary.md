# Bench results: rust-slo-rerun 20261221T092803Z

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus256-warmup (warmup) | 15277 | 491.8 | 218.1 | 2174.2 | 5035.9 | 0 | 10.30 | 8.02 | 0.08 | 0.22 | 1 | 571, 571 | 571 | valid |
| vus256-1 | 60545 | 499.9 | 215.8 | 2159.4 | 5052.1 | 0 | 10.68 | 8.11 | 0.09 | 0.21 | 1 | 603, 603 | 603 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 256 | 1 | 499.9 [499.9-499.9] | 215.8 [215.8-215.8] | 2159.4 [2159.4-2159.4] | 5052.1 [5052.1-5052.1] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 256 users |
|---|---|
| release_notes_unread | 51.7 / 55.3 / 57.0, 11896 |
| graphql_get_assignments | 302.2 / 312.5 / 317.2, 11345 |
| conversations_unread | 61.4 / 65.5 / 67.4, 9553 |
| content_shares_unread | 56.5 / 60.4 / 62.0, 7501 |
| planner_items | 218.4 / 229.2 / 233.2, 3389 |
| calendar_events | 2127.9 / 2162.9 / 2175.6, 3274 |
| course_sections | 425.0 / 438.1 / 447.0, 1789 |
| assignment_groups | 2525.0 / 2639.0 / 2736.8, 1483 |
| course_users | 484.2 / 499.5 / 507.2, 1381 |
| gradebook | 922.9 / 944.2 / 953.0, 1238 |
| modules_page | 1100.0 / 1125.5 / 1140.4, 1219 |
| gradebook_submissions | 5073.0 / 5316.7 / 5402.8, 1128 |
| dashboard | 793.8 / 813.0 / 821.9, 898 |
| dashboard_cards | 327.0 / 338.9 / 344.1, 724 |
| course_home | 1617.8 / 1649.2 / 1663.2, 661 |
| assignment_page | 1186.9 / 1219.5 / 1233.4, 508 |
| discussion_page | 749.9 / 778.0 / 791.9, 456 |
| modules_api | 514.3 / 526.9 / 535.9, 386 |
| pages_api | 539.9 / 553.3 / 562.1, 397 |
| create_discussion_entry | 1129.3 / 1207.3 / 1233.6, 361 |
| assignments_index | 761.3 / 779.7 / 787.3, 291 |
| grade_submission | 2604.3 / 2655.1 / 2671.8, 232 |
| course_enrollments | 464.2 / 478.0 / 482.2, 169 |
| account_users | 381.8 / 391.9 / 398.6, 141 |
| discussion_topics_api | 876.2 / 895.5 / 901.0, 125 |
