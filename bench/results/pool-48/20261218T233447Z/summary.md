# Bench results: pool-48 20261218T233447Z

**Verdict: VALID**

Startup: 0.14 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 5096 | 500.6 | 30.0 | 274.3 | 628.3 | 0 | 8.41 | 7.78 | 0.05 | 0.20 | 1 | 386, 386 | 386 | valid |
| vus32-1 | 30714 | 509.8 | 30.3 | 275.1 | 633.8 | 0 | 9.02 | 8.04 | 0.06 | 0.20 | 1 | 402, 402 | 402 | valid |
| vus128-warmup (warmup) | 5379 | 506.8 | 108.2 | 1067.8 | 2432.3 | 0 | 9.71 | 7.86 | 0.07 | 0.22 | 1 | 461, 461 | 461 | valid |
| vus128-1 | 30631 | 505.3 | 109.7 | 1067.5 | 2491.0 | 0 | 10.34 | 8.28 | 0.08 | 0.21 | 1 | 491, 491 | 491 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 509.8 [509.8-509.8] | 30.3 [30.3-30.3] | 275.1 [275.1-275.1] | 633.8 [633.8-633.8] |
| 128 | 1 | 505.3 [505.3-505.3] | 109.7 [109.7-109.7] | 1067.5 [1067.5-1067.5] | 2491.0 [2491.0-2491.0] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 4.5 / 6.2 / 7.0, 5861 | 24.0 / 26.7 / 28.0, 5812 |
| graphql_get_assignments | 35.3 / 39.7 / 41.6, 5742 | 146.6 / 153.6 / 156.8, 5815 |
| conversations_unread | 5.7 / 7.5 / 8.4, 4884 | 28.8 / 31.8 / 33.1, 4843 |
| content_shares_unread | 5.0 / 6.8 / 7.6, 3856 | 26.4 / 29.1 / 30.5, 3788 |
| planner_items | 31.1 / 35.1 / 37.0, 1718 | 109.8 / 116.7 / 119.6, 1747 |
| calendar_events | 263.1 / 275.0 / 279.5, 1644 | 1043.7 / 1063.0 / 1075.2, 1602 |
| course_sections | 40.5 / 44.9 / 47.3, 948 | 199.9 / 208.0 / 214.8, 905 |
| assignment_groups | 310.1 / 330.0 / 339.0, 788 | 1235.7 / 1285.8 / 1325.7, 803 |
| course_users | 54.7 / 60.8 / 65.4, 708 | 233.0 / 242.3 / 246.5, 698 |
| gradebook | 97.5 / 106.0 / 109.4, 613 | 440.6 / 453.7 / 461.7, 657 |
| modules_page | 141.5 / 155.4 / 205.6, 609 | 541.0 / 555.4 / 562.0, 625 |
| gradebook_submissions | 636.9 / 670.1 / 684.0, 553 | 2496.6 / 2608.9 / 2650.7, 572 |
| dashboard | 95.6 / 102.8 / 105.8, 494 | 386.7 / 397.1 / 402.3, 406 |
| dashboard_cards | 44.4 / 49.4 / 52.0, 394 | 161.7 / 171.0 / 175.3, 399 |
| course_home | 212.0 / 224.0 / 234.4, 361 | 804.3 / 823.2 / 832.5, 352 |
| assignment_page | 138.2 / 150.7 / 175.2, 221 | 575.2 / 594.2 / 601.9, 294 |
| discussion_page | 88.6 / 106.6 / 136.2, 225 | 362.1 / 376.1 / 390.4, 220 |
| modules_api | 61.6 / 69.8 / 132.0, 224 | 250.3 / 260.9 / 266.0, 217 |
| pages_api | 58.2 / 63.4 / 65.6, 182 | 257.4 / 267.0 / 269.2, 195 |
| create_discussion_entry | 187.1 / 211.7 / 323.9, 197 | 580.9 / 623.2 / 642.4, 202 |
| assignments_index | 85.2 / 93.1 / 120.5, 156 | 367.2 / 376.8 / 379.0, 140 |
| grade_submission | 401.3 / 427.5 / 437.4, 116 | 1322.9 / 1353.1 / 1372.7, 132 |
| course_enrollments | 48.3 / 54.3 / 55.3, 73 | 222.3 / 231.2 / 235.1, 65 |
| account_users | 69.9 / 74.6 / 75.8, 73 | 200.7 / 208.8 / 211.9, 86 |
| discussion_topics_api | 116.0 / 123.1 / 125.4, 74 | 433.4 / 449.0 / 454.7, 56 |
