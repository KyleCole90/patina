# grading-config

**Ported (Rust serves them):** 29 of 40 route rows. Covered: grading periods index and show (course); period sets index; `grading_standards_api` index, show, create, update and destroy; the JSON format of `grading_standards#index`, plus its create, update and destroy; `grading_schemes_json` detail_list, summary_list, show, default, account_default, archive and update. Rust also implements the course and account policy for these, the period and set serializers, jsonapi pagination, GradingStandard validations, the Psych YAML for `data`, usage counts, and the nullify of account defaults on delete.

**Fallback (Rails serves them, each with a named reason):** the HTML pages of `grading_standards#index` and `account_grading_settings#index` ("grading page as HTML": the account and course nav are not ported). All grading period writes and all grading period set writes, which recompute scores and enqueue jobs: unrouted, so proxied. A `grading_standards` write with a JSON body ("non-form request body"). Points-based scheme data, which Psych stores as BigDecimal. Deleting a used scheme (Rails answers 500). Anonymous requests. 404s off the API, which render an error page.

## Gates
1. **HTTP parity** (`rust/scripts/grading_config/http_diff.sh`, slot 5): 1156 of 1157 identical. That is 1116 of 1116 reads across 6 users, both auth kinds, XHR and string ids. Writes are 40 of 41, with responses and DB rows compared after each one, starting from a restored snapshot. The one difference is DELETE of a used course scheme: Rails answers 500 to both requests (Rust falls back), and `error_report_id` goes up by one between them.
2. **Check suite** (41 files, 811 examples, `both-modes.sh` with SLOT=5). Rust mode: 7 failures. External (Rails only): 9 failures. 4 examples fail in both modes and are not this group's: speedgrader_comments_spec:166 and speedgrader_teacher_spec:114, :128 and :161 (inactive and concluded students). Rust mode had 3 failures that Rails did not: course_settings_spec:335 and :698 (JS error `fixDialogButtons`, which Rails hit on :97, :126 and :625), and speedgrader_spec:1164 (a drive.google.com CSP error). All 3 pass on rerun, so they are flakes. External had 5 failures that Rust did not: course_settings_spec:97, :126 and :625, and speedgrader_teacher_spec:287 and :420.
3. **Served by Rust** during the gate 2 rust run: 595 requests served by Rust and 109 proxied. Fallback reasons: grading page as HTML 57, non-form request body 15, points-based scheme data 3, grading period routing 404 1. The rest went straight to the proxy (period and set writes, and method-override POSTs).
4. **Negative control:** with `calculated_value` scaled by 10 instead of 100, `grading_standards_api_spec` failed :179 and :195 (create account and create course standards). Reverted, and it went back to 37 of 37.

## Cost
| | |
|---|---|
| Start / end (UTC) | 2026-11-23 12:50 / 14:52 |
| Ruby lines covered (route-groups.md) | 2314 (1370 code) |
| Rust lines added | 2465 (crates), plus 357 of gate scripts |
| Commits | 8c92a759b08, 1ceeb359927, ae4f20f4f0c, 94b6d2c6740, cc4453dbd02, 39e748516b7, plus this doc |
| Shared-layer changes | `Page::links` (paginate.rs) and `Params::has` (params.rs), each in its own commit and backwards compatible. I also added a duplicate `Params::pairs`, which ae4f20f4f0c removed. |
| Blocked / slowed | Gate 2 wall time (about 75 min for the two modes). A SIGPIPE and a "text file busy" in my build script left a stale binary on the server for one diff round. The policy crate's sync `Features` needed a flag cache that refills and asks again. Psych quoting and ActiveRecord's lazy attribute key order on update responses had to be measured, since I could not derive them. |
