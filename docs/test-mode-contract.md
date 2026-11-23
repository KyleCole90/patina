# Server test-mode contract

The spec harness (`spec/support/external_server.rb`) can drive an app server in another
process. Set `CANVAS_EXTERNAL_SERVER=http://host:port` in the spec process. Unset, the harness
is stock: in-process app, transactional fixtures. Any server that implements this page can sit
behind it. The Rails implementation is `rust/harness/rails_test_mode.rb`, loaded when the server
boots with `CANVAS_TEST_SERVER_MODE=1`. `rust/scripts/rails-test-server.sh` starts it.

## What the harness does on its side

- Commits data. No shared transaction, once-ler runs as `before(:each)`, and after each example
  it deletes every non-empty table and recreates the dummy root account (id 0).
- Sends every selenium and request-spec HTTP request to the server unchanged: method, path and
  query, body, all headers, `Host` as the client sent it (`www.example.com` for request specs,
  the in-test proxy's `ip:port` for selenium), plus `X-Forwarded-Proto` and the headers below.
- Does not follow redirects and keeps cookies itself (browser, or rack-test's jar).

## Request headers

Honor these only in test mode. Each one is per request and replaces a stub the spec would have
put on an in-process app. A missing header means the server's normal behavior.

| Header | Semantics |
|---|---|
| `X-Canvas-Test-Reset: 1` | Before handling, drop every process cache that can shadow a DB write: settings, feature flags, special accounts (`Account.default`, site admin), notifications, folder paths, dynamic settings, request store, and the shard list (`switchman_shards`, including which row is the default shard). Sent on every request, because specs flip settings and flags mid-example. |
| `X-Canvas-Test-Pseudonym: <id>` | Authenticate the request as a browser session for pseudonym `<id>`, as if it had logged in, with no login side effects. Applies whenever the app would look for a session; token auth in the same request still wins. |
| `X-Canvas-Test-Forgery: 0\|1` | Turn CSRF verification off or on for this request. The server's own default is off. |
| `X-Canvas-Test-Domain-Root-Account: <id>` | Use account `<id>` as the domain root account instead of `Account.default`. |
| `X-Canvas-Test-Host: <host:port>` | Use this as the default host and file host when building absolute URLs. |
| `X-Canvas-Test-Cdn-Host: <host>` | Use this as the CDN host for this request. |
| `X-Canvas-Test-Rcs-Host: <url>` | Use this as the rich content service host (`RICH_CONTENT_APP_HOST`), and sign services JWTs with the fixed test secret `astringthatisactually32byteslong` for both signing and encryption. |
| `X-Canvas-Test-Now: <iso8601, usec>` | The request's current time. The clock runs forward from it during the request. |
| `X-Canvas-Test-Time-Frozen: 1` | With `Now`, the clock stays at `Now` for the whole request. |

State set by a header must not leak into the next request, including when a response body
streams after the handler returns.

## Boot config

- **Process.** `RAILS_ENV=test` behavior: background work the app runs inline in tests stays
  inline, enqueued jobs go to the shared `delayed_jobs` table, default time zone UTC, mail
  delivery off. Handle one request at a time (the clock headers are process-wide in Rails).
- **Database.** The spec process's DB (`canvas_test`), autocommit, no wrapping transaction.
  Rows the spec deletes between examples must not survive in a server cache past the next
  `Reset`.
- **Session cookie.** `_normandy_session`, `encrypted_cookie_store`. The secret is fixed for
  the server's lifetime. Rails reads it at boot from the `session_secret_key` setting.
- **Security.** Same `config/security.yml` encryption key as the spec process, so access
  tokens the spec mints (`AccessToken#full_token`) verify on the server.
- **Domain.** `config/domain.yml` test domain (`localhost`). URLs in responses use the
  request's `Host` unless `X-Canvas-Test-Host` says otherwise.
- **Files.** Local storage under the shared `tmp/files` (same mount in both containers).
- **Redis.** Same `config/redis.yml` URL and db. The harness flushes it before every example.
- **Routes.** Test-only routes such as `/test/mock_lti/*` exist, as in `RAILS_ENV=test`.
- **Health.** `GET /health_check` returns 200 when ready.
