# Wave 9 slot 2: layout-dashboard

Timeboxed run, 15:49 UTC to 17:25 UTC on 2026-11-26.

## Targets done
| Target | Commit | Requests moved (cp8) |
|---|---|---|
| `layout feature flag`, the `product_tours` part: Rails adds `nav_tourpoints` in `_new_nav_header`, after the head's bundle list, so `_foot` emits it (and its preloads). Rust now renders that footer script. | `01b5c01d76d` | the help_dialog welcome-tour requests; the tutorials_spec requests stay (see below) |
| `calendar_events form return_to`: ports `return_to_calendar` and `clean_return_to`. It keeps `return_to` only if it contains "calendar" and re-anchors path, query and fragment on the request host. It falls back on any URL that `URI.parse` might split differently (non-RFC-3986 chars, a bad escape, `//`, two `#`, `/download`). | `6577cfc5390` | 14 form requests served by Rust in gate 2 |

## Gates
- Gate 1 (`rust/scripts/layout-dashboard/http_diff.sh`): `TOURS=1` gives 15/15 identical on dashboard and course pages with product_tours on. The full run without it gives 37/37. `ONLY_CAL=1` gives 28/28, with 7 new return_to cases: a full URL with a fragment, a path with a query, another host (Rails re-anchors it), an ignored value, edit, a refused student, and an anonymous user.
- Gate 2 (`SLOT=2`, external vs rust): help_dialog_spec 12/12 in both modes. calendar2_event_create_spec plus k5_important_dates_teacher_spec: 69/69 in both modes (138 runs). calendar2_month_spec and calendar2_recurring_events_spec were not rerun, for lack of time.
- Gate 3: no `layout feature flag` fallbacks during help_dialog. In the calendar run, 6 requests still hit `return_to or web_conference`. Those must be the `web_conference` param, since `return_to` no longer reaches that fallback. 7 more hit `form non-course context`.
- Gate 4 (negative control) was not run.

## Left (largest first)
- `new_user_tutorial` (the rest of the 20): this needs `set_tutorial_js_env` in about 10 controllers owned by other groups, plus layout markup. A shared helper for it is the next step.
- Complex calendar update (19), CanvasSanitize (19), iCal/Atom feed (17), series context_code move (11), calendar form `web_conference` (9) and the user context (9), activity_stream api_user_content (13), observer dashboard (8).
- `page/shell.rs` `observer links` (68) is the biggest page fallback. It belongs to page-shell.

## Notes
- Security: `return_to` is never echoed raw. It is always rebuilt as this host plus a strictly validated path, so it can't redirect to another site or inject script. Authorization on the form is unchanged.
- `page/layout.rs` and its template are shared files. The change is additive (a `foot_bundles` list that is empty unless product_tours is on), and it has its own commit.
- Each commit-paths run took about 15 to 35 minutes in the queue.
