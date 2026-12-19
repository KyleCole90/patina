# Bench results: pool-48 20261219T000500Z

**Verdict: VALID**

Startup: 0.12 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 5102 | 502.9 | 29.8 | 271.5 | 622.3 | 0 | 8.51 | 7.77 | 0.06 | 0.19 | 1 | 378, 378 | 378 | valid |
| vus32-1 | 30677 | 509.4 | 30.4 | 275.5 | 631.7 | 0 | 9.04 | 8.01 | 0.06 | 0.20 | 1 | 392, 392 | 392 | valid |
| vus128-warmup (warmup) | 5418 | 508.6 | 107.8 | 1055.5 | 2420.6 | 0 | 9.79 | 7.90 | 0.08 | 0.22 | 1 | 457, 457 | 457 | valid |
| vus128-1 | 30708 | 506.7 | 109.3 | 1065.1 | 2482.8 | 0 | 10.34 | 8.27 | 0.09 | 0.21 | 1 | 490, 490 | 490 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 509.4 [509.4-509.4] | 30.4 [30.4-30.4] | 275.5 [275.5-275.5] | 631.7 [631.7-631.7] |
| 128 | 1 | 506.7 [506.7-506.7] | 109.3 [109.3-109.3] | 1065.1 [1065.1-1065.1] | 2482.8 [2482.8-2482.8] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 4.5 / 6.2 / 7.1, 5854 | 24.0 / 26.8 / 28.0, 5828 |
| graphql_get_assignments | 35.3 / 39.8 / 42.3, 5740 | 146.4 / 153.2 / 156.1, 5832 |
| conversations_unread | 5.7 / 7.5 / 8.4, 4878 | 28.7 / 31.8 / 33.1, 4859 |
| content_shares_unread | 5.0 / 6.8 / 7.6, 3844 | 26.3 / 29.1 / 30.4, 3795 |
| planner_items | 31.1 / 35.2 / 37.4, 1716 | 109.5 / 116.6 / 119.4, 1753 |
| calendar_events | 262.4 / 275.0 / 286.5, 1644 | 1041.5 / 1061.3 / 1076.7, 1604 |
| course_sections | 40.3 / 45.4 / 47.8, 946 | 199.0 / 208.5 / 212.4, 906 |
| assignment_groups | 309.1 / 330.5 / 347.8, 789 | 1232.5 / 1285.7 / 1332.8, 805 |
| course_users | 54.9 / 60.6 / 65.9, 704 | 233.3 / 243.0 / 248.9, 699 |
| gradebook | 97.6 / 105.8 / 116.1, 614 | 439.8 / 454.3 / 460.8, 657 |
| modules_page | 141.5 / 159.1 / 210.2, 609 | 541.1 / 556.3 / 563.0, 626 |
| gradebook_submissions | 635.3 / 672.4 / 696.7, 553 | 2491.4 / 2605.2 / 2642.8, 573 |
| dashboard | 95.5 / 103.2 / 107.1, 494 | 385.3 / 397.6 / 401.5, 408 |
| dashboard_cards | 44.4 / 50.4 / 52.3, 394 | 161.5 / 171.1 / 175.5, 400 |
| course_home | 210.4 / 227.1 / 242.1, 361 | 803.0 / 819.3 / 833.4, 354 |
| assignment_page | 139.2 / 152.4 / 184.9, 220 | 574.3 / 594.2 / 603.7, 294 |
| discussion_page | 88.8 / 104.4 / 110.6, 225 | 360.3 / 377.0 / 383.7, 221 |
| modules_api | 62.0 / 68.6 / 126.8, 224 | 249.6 / 259.6 / 266.6, 216 |
| pages_api | 58.3 / 63.8 / 67.5, 182 | 258.6 / 267.7 / 271.6, 196 |
| create_discussion_entry | 185.7 / 209.2 / 342.0, 196 | 581.1 / 625.6 / 647.5, 202 |
| assignments_index | 85.8 / 92.6 / 106.5, 156 | 366.4 / 378.0 / 385.2, 141 |
| grade_submission | 404.0 / 432.0 / 446.0, 116 | 1324.1 / 1351.3 / 1368.4, 132 |
| course_enrollments | 49.0 / 55.1 / 59.1, 73 | 223.4 / 229.4 / 236.2, 65 |
| account_users | 69.7 / 74.9 / 76.1, 71 | 201.0 / 208.7 / 213.3, 86 |
| discussion_topics_api | 116.6 / 123.3 / 132.9, 74 | 435.7 / 446.1 / 458.8, 56 |
