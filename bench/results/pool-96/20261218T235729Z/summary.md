# Bench results: pool-96 20261218T235729Z

**Verdict: VALID**

Startup: 0.12 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 4975 | 484.9 | 30.9 | 286.0 | 642.3 | 0 | 8.35 | 7.78 | 0.05 | 0.20 | 1 | 377, 377 | 377 | valid |
| vus32-1 | 27480 | 455.6 | 32.5 | 317.6 | 695.0 | 0 | 8.36 | 7.54 | 0.06 | 0.20 | 1 | 390, 390 | 390 | valid |
| vus128-warmup (warmup) | 4818 | 448.9 | 129.1 | 1196.5 | 2660.2 | 0 | 8.99 | 8.35 | 0.07 | 0.24 | 1 | 467, 467 | 466 | valid |
| vus128-1 | 27389 | 449.3 | 125.2 | 1280.0 | 2594.7 | 0 | 9.62 | 8.70 | 0.08 | 0.23 | 1 | 499, 499 | 499 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 455.6 [455.6-455.6] | 32.5 [32.5-32.5] | 317.6 [317.6-317.6] | 695.0 [695.0-695.0] |
| 128 | 1 | 449.3 [449.3-449.3] | 125.2 [125.2-125.2] | 1280.0 [1280.0-1280.0] | 2594.7 [2594.7-2594.7] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 5.0 / 7.8 / 9.4, 5251 | 25.2 / 36.1 / 42.4, 5234 |
| graphql_get_assignments | 39.2 / 48.5 / 61.3, 5131 | 156.4 / 223.1 / 244.0, 5188 |
| conversations_unread | 6.3 / 9.4 / 11.7, 4376 | 30.5 / 43.6 / 50.5, 4345 |
| content_shares_unread | 5.6 / 8.6 / 10.8, 3452 | 27.9 / 39.7 / 45.8, 3374 |
| planner_items | 34.5 / 42.3 / 53.8, 1543 | 126.1 / 182.1 / 197.3, 1569 |
| calendar_events | 293.3 / 327.8 / 415.3, 1454 | 1108.3 / 1525.0 / 1587.3, 1441 |
| course_sections | 45.1 / 55.6 / 72.2, 857 | 206.5 / 290.7 / 308.8, 824 |
| assignment_groups | 344.0 / 397.8 / 499.1, 708 | 1305.3 / 1806.4 / 1879.1, 715 |
| course_users | 60.1 / 73.5 / 88.3, 625 | 248.1 / 351.5 / 386.7, 616 |
| gradebook | 107.8 / 125.8 / 161.5, 552 | 474.0 / 662.2 / 697.2, 567 |
| modules_page | 157.2 / 199.6 / 242.4, 552 | 592.7 / 825.4 / 892.4, 545 |
| gradebook_submissions | 703.6 / 804.6 / 1010.0, 495 | 2611.2 / 3543.1 / 3715.6, 510 |
| dashboard | 105.9 / 121.4 / 150.6, 442 | 415.2 / 580.8 / 602.5, 353 |
| dashboard_cards | 48.2 / 57.1 / 69.9, 346 | 170.0 / 241.4 / 259.9, 346 |
| course_home | 233.4 / 266.3 / 343.7, 317 | 880.1 / 1197.3 / 1239.2, 314 |
| assignment_page | 154.0 / 182.4 / 236.1, 197 | 628.8 / 879.4 / 927.8, 268 |
| discussion_page | 99.6 / 119.0 / 143.9, 200 | 395.6 / 552.3 / 573.3, 204 |
| modules_api | 68.8 / 96.8 / 121.4, 196 | 272.0 / 376.8 / 402.0, 197 |
| pages_api | 64.4 / 77.4 / 85.4, 167 | 275.3 / 395.4 / 414.2, 172 |
| create_discussion_entry | 200.7 / 236.5 / 281.0, 173 | 700.3 / 961.0 / 1031.0, 184 |
| assignments_index | 96.4 / 114.6 / 142.1, 144 | 395.2 / 552.8 / 585.8, 125 |
| grade_submission | 439.0 / 504.9 / 652.3, 105 | 1536.6 / 2090.9 / 2192.9, 118 |
| course_enrollments | 53.1 / 74.3 / 81.9, 68 | 232.0 / 329.2 / 342.6, 57 |
| account_users | 72.8 / 82.8 / 99.2, 64 | 214.1 / 301.0 / 335.5, 73 |
| discussion_topics_api | 131.3 / 145.4 / 198.9, 65 | 472.5 / 668.4 / 686.4, 50 |
