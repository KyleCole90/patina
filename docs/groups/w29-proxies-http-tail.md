# w29 proxies-http-tail (slot 11)

Closes the four HTTP parity tails that the cp28 probes found (cp28
Part 4). Gemini (neon) wrote most of the code. Opus finished it after
the pause: it rebased onto `42f524a96e7`, fixed the last gate 1 diffs,
and ran the gates.

## Counts

| | before | after |
|---|---|---|
| Gate 1 cases that differ from Rails (`diff.py`, 52 cases) | 52 at cp28 probes, 5 at pause | 0 |
| Static multi-range: Rust status vs Rails 206 | 200 | 206, 164 B and 166 B multipart |
| 416 body vs Rails' 25 B | 0 B | 25 B plus `x-cascade: pass` |
| Throttle runs before `ActionDispatch::Static` | yes | no (static is the outermost layer) |
| Request size caps with no Rails counterpart (413) | 16/32/64 MiB | none; Rack's 4 MiB form and 16 MiB multipart limits give the same 500 failsafe |
| Tabs `full_url` with `:3000` / `https :8443` | port dropped | port kept |
| Deadlines past year 262143 on quiz and enrollment paths | panic or truncation | `WideTime` |

## SHAs

- `f2ce804e4b0` Serve static files ahead of throttling like Rails
- `97a1c18d42d` Keep a non-default port in tabs full_url
- `257642cb318` Read quiz and enrollment deadlines as WideTime
- `d4780df9a83` Match Rack body limits instead of 413 caps
  (includes the gate 1 script `rust/scripts/w29-proxies-http-tail/`)

## Gates

- Write safety: 0 fallbacks after a write.
- Gate 1 (`rust/scripts/w29-proxies-http-tail/diff.py` with `seed.rb`):
  52/52. It covers static files (1-14), tabs (15-27), wide deadlines
  (28-38), body limits (39-50), and throttle before static (51-52).
  Each case sends the exact trigger, and a 65 MiB signed upload stores
  the same size and md5 in both servers. On failure the script now
  prints a unified diff. That diff showed that one "whitespace only"
  case left at the pause was a real bug: the gradebook upload form
  action.
- Gate 2 (rust mode, slot 11, 11 check-suite files): 482/482.
  Rails mode passed 482/482 before the pause, and no spec files
  changed since.
- Gate 3: 977 requests served by Rust, 0 by the proxy, 0 panics.
- Gate 4 negative control: one mutant dropped the tabs port, returned
  200 for multi-range, and echoed the plural gradebook path. Gate 1 then
  failed exactly those 12 cases (5, 6, 12, 15-16, 19, 22-24, 26-27, 45).
  The source was restored before landing.
- Unit tests: `canvas-web-core` `static_files`, `tabs` and `file_store`:
  15/15.

## Fixes made after the pause

- `/files_api` success redirect: Rails' `ApplicationController#cache_buster`
  adds `Cache-Control: no-store` and `Pragma: no-cache` to every non-XHR
  response, not only to 400s.
- Gradebook upload form: `form_tag({})` is `url_for` of the current
  action, so a POST to `/courses/:id/gradebook_uploads` renders the
  singular `/gradebook_upload` route (checked with `url_for` in Rails).
- Quiz show page: dates before 1582-10-15 render as Julian
  (`Time#to_date`), so `1582-10-04` shows as `Sep 24, 1582`. The due date
  span puts the date on its own line, as the ERB does.
- `diff.py`: the snapshot `validation_token` scrub accepts Psych's
  quoted form, which depends on the random token (`/\A0[0-7]*[89]/`).
  Whitespace between tags is normalized.

## Left

Nothing in this area.
