# Bench results: rails-jobgen 20261221T094228Z

**Verdict: VALID**

Startup: 36.62 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 755 | 69.6 | 329.2 | 1298.0 | 1807.5 | 0 | 18.96 | 1.54 | 0.09 | 0.04 | 25 | 1048, 927 | 22378 | valid |
| vus32-1 | 65802 | 137.0 | 112.7 | 640.3 | 997.6 | 0 | 21.16 | 1.83 | 0.12 | 0.07 | 25 | 1159, 1124 | 27035 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 137.0 [137.0-137.0] | 112.7 [112.7-112.7] | 640.3 [640.3-640.3] | 997.6 [997.6-997.6] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 21.7 / 475.2 / 596.3, 12659 |
| graphql_get_assignments | 533.8 / 984.2 / 1136.9, 12289 |
| conversations_unread | 21.4 / 476.7 / 594.8, 10458 |
| content_shares_unread | 27.7 / 486.7 / 601.9, 8094 |
| planner_items | 38.3 / 520.3 / 682.3, 3716 |
| calendar_events | 408.6 / 878.3 / 1007.8, 3524 |
| course_sections | 30.6 / 496.5 / 609.5, 2049 |
| assignment_groups | 387.6 / 819.0 / 965.8, 1724 |
| course_users | 312.9 / 760.8 / 899.3, 1536 |
| gradebook | 148.6 / 606.8 / 723.3, 1350 |
| modules_page | 162.0 / 635.0 / 761.8, 1313 |
| gradebook_submissions | 375.9 / 842.3 / 1013.0, 1174 |
| dashboard | 120.5 / 573.1 / 681.4, 1028 |
| dashboard_cards | 55.4 / 473.5 / 631.1, 816 |
| course_home | 204.7 / 709.2 / 795.2, 755 |
| assignment_page | 202.1 / 655.3 / 773.1, 480 |
| discussion_page | 153.9 / 627.4 / 737.5, 486 |
| modules_api | 150.9 / 551.9 / 738.7, 469 |
| pages_api | 77.6 / 557.1 / 665.3, 420 |
| create_discussion_entry | 137.2 / 605.0 / 688.1, 430 |
| assignments_index | 140.1 / 627.2 / 689.6, 325 |
| grade_submission | 203.4 / 688.3 / 771.7, 250 |
| course_enrollments | 474.6 / 965.5 / 1110.8, 161 |
| account_users | 160.8 / 606.3 / 731.1, 147 |
| discussion_topics_api | 153.8 / 672.7 / 791.3, 149 |
