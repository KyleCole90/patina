# Bench results: pool-24 20261218T234511Z

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 4780 | 465.8 | 30.5 | 296.7 | 682.1 | 0 | 7.89 | 6.59 | 0.05 | 0.19 | 1 | 376, 376 | 375 | valid |
| vus32-1 | 28740 | 477.0 | 30.9 | 291.7 | 686.4 | 0 | 8.51 | 6.92 | 0.05 | 0.18 | 1 | 394, 394 | 394 | valid |
| vus128-warmup (warmup) | 4920 | 461.6 | 116.5 | 1165.8 | 2661.2 | 0 | 8.26 | 6.48 | 0.05 | 0.21 | 1 | 456, 456 | 456 | valid |
| vus128-1 | 27335 | 450.9 | 118.0 | 1224.6 | 2756.3 | 0 | 8.64 | 6.70 | 0.05 | 0.18 | 1 | 492, 492 | 492 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 477.0 [477.0-477.0] | 30.9 [30.9-30.9] | 291.7 [291.7-291.7] | 686.4 [686.4-686.4] |
| 128 | 1 | 450.9 [450.9-450.9] | 118.0 [118.0-118.0] | 1224.6 [1224.6-1224.6] | 2756.3 [2756.3-2756.3] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 5.3 / 6.9 / 7.8, 5490 | 27.6 / 30.7 / 50.1, 5220 |
| graphql_get_assignments | 38.3 / 42.0 / 44.1, 5373 | 163.7 / 172.6 / 291.4, 5175 |
| conversations_unread | 6.5 / 8.2 / 9.2, 4582 | 32.8 / 36.3 / 59.1, 4342 |
| content_shares_unread | 5.9 / 7.5 / 8.2, 3595 | 30.2 / 33.5 / 49.5, 3366 |
| planner_items | 31.2 / 34.6 / 35.9, 1597 | 118.5 / 127.4 / 203.7, 1566 |
| calendar_events | 281.2 / 291.5 / 296.5, 1524 | 1154.5 / 1178.7 / 1719.4, 1438 |
| course_sections | 46.1 / 50.6 / 52.6, 897 | 228.0 / 239.3 / 385.7, 823 |
| assignment_groups | 332.1 / 349.6 / 364.5, 740 | 1369.1 / 1459.5 / 2004.0, 713 |
| course_users | 58.5 / 63.1 / 65.1, 654 | 260.9 / 274.7 / 470.4, 615 |
| gradebook | 106.2 / 113.4 / 116.0, 579 | 495.3 / 511.7 / 810.8, 563 |
| modules_page | 147.7 / 159.6 / 202.7, 576 | 597.6 / 615.7 / 820.8, 546 |
| gradebook_submissions | 690.1 / 721.8 / 732.5, 519 | 2772.3 / 3104.8 / 3577.3, 510 |
| dashboard | 102.9 / 108.9 / 110.9, 465 | 431.2 / 448.8 / 678.7, 353 |
| dashboard_cards | 47.7 / 52.4 / 54.6, 363 | 180.8 / 191.8 / 315.4, 345 |
| course_home | 219.9 / 232.4 / 237.8, 343 | 886.3 / 906.6 / 1193.2, 313 |
| assignment_page | 146.6 / 155.4 / 173.2, 208 | 640.1 / 665.1 / 956.6, 268 |
| discussion_page | 94.2 / 108.8 / 114.5, 206 | 404.1 / 423.7 / 643.2, 204 |
| modules_api | 65.3 / 70.9 / 117.1, 210 | 278.0 / 290.3 / 429.5, 196 |
| pages_api | 62.8 / 68.1 / 70.4, 175 | 289.4 / 301.2 / 339.7, 172 |
| create_discussion_entry | 175.0 / 191.0 / 197.0, 181 | 617.2 / 675.8 / 998.1, 184 |
| assignments_index | 91.6 / 98.0 / 100.3, 148 | 409.6 / 425.1 / 637.9, 125 |
| grade_submission | 390.4 / 408.5 / 423.1, 109 | 1412.5 / 1501.9 / 1963.8, 118 |
| course_enrollments | 53.8 / 58.0 / 60.3, 69 | 251.0 / 261.1 / 383.5, 57 |
| account_users | 71.0 / 75.9 / 78.3, 66 | 217.7 / 224.3 / 225.3, 73 |
| discussion_topics_api | 121.8 / 126.1 / 127.2, 71 | 475.9 / 485.5 / 563.5, 50 |
