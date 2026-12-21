# Bench results: rust-pgss 20261221T045853Z

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 4979 | 483.7 | 30.3 | 282.6 | 644.5 | 0 | 8.36 | 7.72 | 0.05 | 0.22 | 1 | 362, 362 | 362 | valid |
| vus32-1 | 9243 | 304.2 | 40.8 | 499.3 | 1023.4 | 0 | 6.07 | 5.86 | 0.06 | 0.22 | 1 | 372, 372 | 372 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 304.2 [304.2-304.2] | 40.8 [40.8-40.8] | 499.3 [499.3-499.3] | 1023.4 [1023.4-1023.4] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 8.2 / 12.4 / 15.3, 1788 |
| graphql_get_assignments | 60.7 / 79.1 / 90.3, 1699 |
| conversations_unread | 10.1 / 15.7 / 18.5, 1493 |
| content_shares_unread | 8.9 / 13.7 / 17.1, 1135 |
| planner_items | 53.0 / 70.6 / 76.6, 549 |
| calendar_events | 443.5 / 550.6 / 601.8, 462 |
| course_sections | 70.2 / 91.5 / 99.7, 291 |
| assignment_groups | 524.1 / 647.3 / 688.6, 246 |
| course_users | 93.3 / 122.5 / 133.2, 222 |
| gradebook | 173.1 / 216.4 / 243.7, 187 |
| modules_page | 242.5 / 318.1 / 360.5, 192 |
| gradebook_submissions | 1035.4 / 1318.1 / 1396.0, 161 |
| dashboard | 165.2 / 208.7 / 228.3, 143 |
| dashboard_cards | 75.0 / 100.2 / 113.8, 128 |
| course_home | 352.8 / 450.9 / 481.4, 102 |
| assignment_page | 236.7 / 310.8 / 333.2, 61 |
| discussion_page | 156.0 / 209.2 / 221.1, 73 |
| modules_api | 109.7 / 203.2 / 236.6, 62 |
| pages_api | 102.4 / 123.2 / 136.0, 56 |
| create_discussion_entry | 316.5 / 382.4 / 409.5, 55 |
| assignments_index | 148.5 / 187.2 / 194.1, 41 |
| grade_submission | 695.1 / 852.7 / 891.6, 32 |
| course_enrollments | 89.3 / 125.1 / 129.5, 24 |
| account_users | 100.3 / 120.0 / 121.8, 27 |
| discussion_topics_api | 209.2 / 234.5 / 236.8, 14 |
