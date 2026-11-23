# Foundation spec: what Rust must share with Rails

Goal: let a proxy split traffic between Rails and the Rust port on one Postgres
schema, so both sides must agree on cookies, CSRF, auth, IDs, permissions, API
shape, page boot, and the jobs table. Each rule cites its source. Gem paths
are relative to the gem root under `/home/docker/.gem/3.4/gems/` in the web
image (versions: encrypted_cookie_store-instructure 1.2.15, authlogic 6.4.3
git d155fff, rack 3.2.6, rack-session 2.1.2, actionpack 8.0.5, switchman
4.2.4, inst-jobs 3.3.2).

Headline: **the session cookie payload is Ruby `Marshal`, not JSON**
(`lib/encrypted_cookie_store.rb:150,189`). See section 1 for the options.

## 1. Session cookie

Configuration (`config/initializers/session_store.rb:28-56`):

- Store class `EnhancedCookieStore < ActionDispatch::Session::EncryptedCookieStore`
  (`app/middleware/enhanced_cookie_store.rb:20`). It only adds logging and turns
  `ArgumentError` into `nil`.
- Cookie name `_normandy_session` (`session_store.rb:36`).
- Secret: `Setting.get("session_secret_key", SecureRandom.hex(64), set_if_nx: true)`
  (`session_store.rb:29`), so it is the `value` of the `settings` row with
  `name = 'session_secret_key'`: an ASCII hex string, 128 chars when generated.
- `expire_after` defaults to 1 day (`session_store.rb:49`), overridable by the
  consul/`session_store.yml` config and, per request, by the `sessions` plugin
  setting `session_timeout` in minutes (`app/middleware/sessions_timeout.rb:65-75`).
- When `force_ssl` (production, `config/environments/production.rb:78`):
  `same_site: :none, secure: true` (`session_store.rb:40-43`). Otherwise no
  SameSite attribute (Canvas never calls `load_defaults`, so Rails leaves
  `cookies_same_site_protection` unset; confirm by capture).
- Rack defaults: `path=/`, `httponly` (`rack-session lib/rack/session/abstract/id.rb:240-253`),
  `expires = now + expire_after` (`id.rb:403`).

Wire format (`encrypted_cookie_store.rb`):

1. `plain = Marshal.dump(session_hash)` with `"timestamp"` removed (`:114,118,150`).
2. Cipher AES-128-CBC with PKCS#7 padding (`:14`). Key = `hex_decode(secret[0..32])`,
   the first 32 hex chars giving 16 bytes (`:34`). IV = 16 random bytes (`:151`).
3. Compression on by default (`:26-27`): `zlib_deflate(plain, level 5)`. This is the
   zlib format with its 2-byte header, not raw deflate (`:232-237`). Use the compressed
   bytes only if they are strictly shorter than `plain` (`:154`).
4. `ct = AES(key, iv, body)`, where body is the compressed or plain bytes (`:158`).
5. `ts = now_utc_unix` (u32), written whenever `expire_after` is set, which in Canvas is always (`:159`).
6. MAC = `HMAC-SHA1(key = secret as ASCII string, the full string, not hex-decoded,
   msg = iv || plain || decimal(ts))` (`:252-256`). It is MAC-then-encrypt over the
   **uncompressed** plaintext. `decimal(ts)` is `ts.to_s`, for example `"1763820000"`.
7. `b64(x)` = standard base64, `+/` mapped to `-_`, `=` and newlines stripped (`:223-225`).
8. Value = `b64(iv) + SEP + b64(ct) + "." + b64(mac) + "." + b64(be_u32(ts))`,
   with SEP `" "` when compressed and `"."` when not (`:162-163`).
9. Rack writes it through `URI.encode_www_form_component` (`rack lib/rack/utils.rb:40,408`),
   so the space becomes `+`. Rack decodes on read (`utils.rb:334`).

Decode (`:167-201`): compressed = value contains `" "`. Split on `/\.| /` into at most 4
parts, decrypt, inflate if compressed, then compare the MAC (non-constant-time `==`).
When `expire_after` is set, require `ts` and `now <= ts + expire_after`. Any cipher or
zlib error means no session. After `Marshal.load`, the hash gains `"timestamp" => ts` (`:194`).

Rewrite rules (`:125-144`): write the cookie only if the session changed (compared without
`timestamp`) or if `now > ts + refresh_interval`, where `refresh_interval` = 300 s (`:36`).
So a stable session is re-stamped every 5 minutes. `ts` is also exposed as
`env["encrypted_cookie_store.session_refreshed_at"]` (`:84-86`). Auth compares that value
against `users.last_logged_out` (`lib/authentication_methods.rb:213-221`).

Session hash contents. Keys are strings, because the store stringifies them (`:97`).

- `"session_id"`: 32 hex chars, set on every write (`actionpack .../session/cookie_store.rb:105-112`).
- `"pseudonym_credentials"`: `pseudonyms.persistence_token` (String), and
  `"pseudonym_credentials_id"`: pseudonym id (Integer) (authlogic `session/base.rb:2062-2121`;
  the key is `klass_name.underscore + "_credentials"`, `:554`, `:1018-1019`).
- `"user_id"`: the user's global id, Integer (`authentication_methods.rb:265`).
- `"become_user_id"` (masquerade), `"return_to"`, `"masquerade_return_to"`, `"permissions_key"`
  (a UUID string, `courses_controller.rb:2112`), `"flash"` => `{"discard"=>[...], "flashes"=>{...}}`,
  `"timezone"`, `"locale"`, `"enrollment_uuid"`, `"login_aac"`, `"cas_session"`,
  `"oidc_id_token*"`, `"oauth2"` (a nested hash), `"used_remember_me_token"` (true) and about
  40 more (`grep -rhoE "session\[:[a-z_]+\]\s*="` over app/ lib/).
- Value types seen: String (UTF-8, Marshal `I"..."` plus `:E T`), Integer (ids at or above 2^30
  use Marshal bignum `l`), true/false/nil, Symbol, Array, Hash, and one `Time`
  (`session[:just_logged_out] = Time.now.utc`, `app/controllers/login/shared.rb:191`).

Remember-me cookie `pseudonym_credentials` (`app/models/pseudonym_session.rb:28,59-91`):
2 weeks, httponly. The value comes from `SessionPersistenceToken#pseudonym_credentials`,
and logging in with it rotates the token.

Rust needs:
- A Ruby Marshal 4.8 codec for the subset above, round-trip tested against `Marshal.dump`
  fixtures that Ruby produces. Decode unknown objects into an opaque node that re-encodes
  byte-identically, so Rust can write back a session that Rails created.
- The AES-128-CBC, zlib, HMAC-SHA1, and base64url codec above, plus form-component cookie
  escaping, and the 5-minute refresh rule with the expiry check.
- A read of `settings.session_secret_key` at boot.
- Alternative that removes Marshal: a small Rails patch that has `EnhancedCookieStore`
  write JSON and read JSON with a Marshal fallback. Rust then speaks JSON only and drops
  any cookie it cannot parse, which forces one re-login. Cost: symbols and `Time` become
  strings, so audit the readers of `just_logged_out` and `oauth2`.

## 2. CSRF

Source: `lib/canvas/request_forgery_protection.rb`,
`gems/canvas_breach_mitigation/lib/canvas_breach_mitigation/masking_secrets.rb`.

- The cookie `_csrf_token` holds a **masked** token: `base64_std(pad32 || (pad32 XOR raw32))`,
  64 bytes, encoded with strict base64 (`masking_secrets.rb:54-59`). `raw32` is the real secret.
- Unmask: base64-decode, then XOR the first 32 bytes with the rest (`:63-71`). A blank or bad
  cookie yields a fresh random token, `SecureRandom.base64(32)`, whose first 32 ASCII bytes
  become the raw token after masking truncates it (`:65,77`).
- Every authenticated request re-masks and re-sets the cookie, because `load_user` calls
  `masked_authenticity_token` first (`authentication_methods.rb:192`, `masking_secrets.rb:30-43`).
  Cookie attributes: domain and secure copied from the session options, `httponly` only on the
  files host (`request_forgery_protection.rb:41-46`), default path. The value is Rack-escaped
  (`+/=` become `%2B%2F%3D`).
- Valid when `unmask(cookie) == unmask(param_or_header)` (`masking_secrets.rb:50-52`).
- Checked requests (`request_forgery_protection.rb:32-38`): skip when the controller turns
  protection off, on GET or HEAD, and when `api_request? && !in_app?`. `api_request?` means
  the path matches `\A/api/` (`application_controller.rb:2356-2359`). `in_app?` means a user
  came from the session (`@pseudonym_session`), or there is no user but a `session[:session_id]`
  exists (`:2942-2944`). So `/api/v1` with a Bearer token skips the check, while `/api/v1` or
  `/api/graphql` from a browser session is checked.
- Token sources: form param `authenticity_token`, or header `X-CSRF-Token`. The frontend reads
  the cookie and sends the header (`ui/shared/graphql/index.ts:37`, `ui/shared/axios/index.js:22`).
- Per-controller exemptions use `protect_from_forgery except:` (for example
  `login/canvas_controller.rb:32` exempts `create`; full list via
  `grep -rn protect_from_forgery app/controllers`).
- On failure: if the `_csrf_token` cookie is blank, redirect to `/login?needs_cookies=1` and
  reset the session. Otherwise a 422 HTML error page, or a JSON error for XHR
  (`application_controller.rb:2242-2276`).

Rust needs: a mask, unmask, and compare function, plus re-setting the cookie on each response
that loads a user. A per-route `csrf_exempt` flag that copies the Rails exemptions. The
`api && !in_app` bypass.

## 3. Authentication

Order inside `load_user` (`lib/authentication_methods.rb:189-346`):

1. JWT or InstAccessToken from the `Authorization: Bearer` header (`:50-106`). Service-to-service
   use only; Rust can defer it.
2. Access token (`:144-177`), tried only for `/api/` requests, a few special actions, or
   file-access routes behind a feature flag. Token string: `Authorization: Bearer <tok>`
   (split on the first space, scheme exactly `Bearer`), else `params["access_token"]` (`:37-44`).
   - Lookup: `crypted_token IN (hmac_sha1_hex(key, tok) for key in [encryption_key,
     *previous_encryption_keys])`, ordered so active rows come first
     (`app/models/access_token.rb:151-171,177-194`). `hmac_sha1` returns the lowercase hex
     `OpenSSL::HMAC.hexdigest("sha1", key, tok)` (`gems/canvas_security/lib/canvas_security.rb:181-185`).
     The key is `security.yml` `encryption_key`, at least 20 chars, from `ENV["ENCRYPTION_KEY"]`
     (`canvas_security.rb:71-83`, `config/security.yml`). A match under an old key is re-hashed and saved.
   - Tokens are 64 chars from CanvasSlug's 50-char alphabet (`access_token.rb:135,322-325`,
     `gems/canvas_slug/lib/canvas_slug.rb:26,49`). `token_hint` holds the first 5 chars.
     The whole presented string is hashed, including any `N~` prefix.
   - Reject when `permanent_expires_at < now` (expired), the token is deleted (revoked),
     `pending`, has no `user_id`, needs a refresh (`expires_at` passed on an auto-expiring dev
     key), or its developer key is unusable or not authorized for the account
     (`access_token.rb:238-302`). Scopes are enforced when `developer_key.require_scopes`
     (`authentication_methods.rb:116-133`).
   - `current_user = token.user`, `real_user = token.real_user` (masquerading token),
     `current_pseudonym = SisPseudonym.for(user, domain_root_account, type: :implicit)`.
     A suspended pseudonym is rejected. Touch `last_used_at` at most every 10 minutes
     (`access_token.rb:264-266`).
3. Session (`authentication_methods.rb:197-250`): `PseudonymSession.find_with_validation`
   reads `session["pseudonym_credentials"]` and `["pseudonym_credentials_id"]`, loads the
   pseudonym by id, and requires `pseudonym.persistence_token == session token`
   (authlogic `base.rb:1950-1971`, cached 5 s, `pseudonym_session.rb:151-158`). The session is
   invalid when its cookie timestamp is older than `users.last_logged_out`, when the CAS ticket
   or OIDC token has expired, or when the pseudonym is suspended (`authentication_methods.rb:209-249`).
   Authlogic also maintains `pseudonyms.last_request_at` with a 10-minute window
   (`pseudonym_session.rb:21-24`).
4. Users that are `unavailable?` count as nobody (`:255-259`). `session[:user_id]` is set to the global id (`:265`).
5. Masquerade (`:300-335`): `as_user_id` (API only) or `session["become_user_id"]`. If
   `target.can_masquerade?(current_user, domain_root_account)`, then `real_current_user =
   current_user` and `current_user = target`. The API answers 401 `{"errors":"Invalid as_user_id"}`
   when the target is not allowed. The UI path `?become_user_id=` redirects to the masquerade
   confirmation page (`:267-297`).

Error JSON (`application_controller.rb:2291-2325`): 401 with `WWW-Authenticate: Bearer realm="canvas-lms"`
(`authentication_methods.rb:429-431`) and `{"errors":[{"message":"Invalid access token."}]}`,
or `"Expired access token."` plus `expired_at`, or `"Revoked access token."`.

Rust needs: an `Auth { user, real_user, pseudonym, real_pseudonym, access_token, source }`
extractor run in that order; HMAC-SHA1 lookup across the key list; the persistence-token check;
the masquerade rule (`can_masquerade?` is a permission check and depends on section 5).
Login, logout, and remember-me can stay on Rails at first, since Rust only has to read sessions.

## 4. Switchman IDs and shards

- `IDS_PER_SHARD = 10_000_000_000_000` (`switchman lib/switchman/shard.rb:6`).
  `global = shard_id * 10^13 + local` (`:650-656`). An id at or above 10^13 is global: shard =
  `id / 10^13`, local = `id % 10^13` (`:373-388`). The short form `"S~L"` parses as `S*10^13+L`
  (`:355-362`), and API ids may use it (`lib/api.rb:739` `ID = '(?:\d+~)?\d+'`).
- With no `switchman_shards` row marked `default`, `Shard.default` is `DefaultShard` with
  `id == "default"`, and `global_id_for(x) == x` (`switchman lib/switchman/default_shard.rb:5-7,28-30`,
  `shard.rb:64-85`). In the `canvas_test` database `switchman_shards` is empty right now, so
  **global id == local id** in this install. Sharding specs still create shards, so the arithmetic
  must exist.
- Rows on a shard store local ids. Foreign keys that point at another shard store the global id.
- Shard per request: `LoadAccount` sets the domain root account to `Account.default` (`app/middleware/load_account.rb`,
  `self.default_domain_root_account`), resolved via `Setting "default_account_id"`
  (`app/models/account.rb:2122-2132`). `infer_shard` returns `Shard.current`. Open-source Canvas
  is one tenant on one shard.
- JSON numbers: ids are JSON integers by default. With `Accept` containing
  `application/json+canvas-string-ids` (`application_controller.rb:2977-2984`), every Integer under
  a key matching `/(^|_)id$/i`, and every Integer element under `/(^|_)ids$/i` when the value is an
  array, becomes a string, applied recursively (`gems/stringify_ids/lib/stringify_ids.rb:21-55`).
  The frontend sends that header on almost every call (`ui/shared/axios/index.js:27`,
  `app/helpers/application_helper.rb:1382`). `ENV` in pages is always stringified
  (`application_controller.rb:720-724`).
- `to_param` and URLs use the short id `S~L` for foreign-shard records (`switchman .../active_record/base.rb:284-287`).

Rust needs: a `GlobalId(i64)` newtype with `shard()`, `local()`, a parser for `"S~L"`, and
`relative_to(shard)`; a serializer pass applying the stringify-ids rule from the request's Accept
header; a single default shard to start, with `Shard::Default` meaning global equals local.

## 5. Permissions

Evaluation model (`gems/adheres_to_policy/lib/adheres_to_policy/`):

- Each model class has `policy.conditions: Map<Right, Vec<Condition>>`. A condition is a predicate
  `(object, user, session) -> bool | JustifiedFailure` plus the set of rights it grants
  (`policy.rb` `given` and `can`, `add_rights`).
- `grants_right?(obj, user, session, right)` = the first condition in declaration order under
  `conditions[right]` that returns true, which grants that right (`instance_methods.rb:251-326`).
  It short-circuits, so the order of conditions only matters for cost.
- A true condition also caches every other right it lists, in process only, because
  `cache_related_permissions = false` (`config/initializers/adheres_to_policy.rb:25`).
- Cache key: `["permissions", obj.cache_key, user.cache_key, session ? (session["permissions_key"] || "default") : nil, right]`
  (`instance_methods.rb:347-357`). Values go to Rails.cache (Redis) for 3600 s plus a per-request
  hash (`cache.rb`). Invalidation relies on `cache_key` containing `updated_at`: touching a row
  invalidates it. `discussion_entry.reply` is never cached (`adheres_to_policy.rb:26`).
- 74 models call `set_policy`. Course has about 35 givens (`course.rb:2101+`), User about 43.

Role permissions (the data-driven core):

- Registry: `config/initializers/permissions_registry.rb` (about 160 permissions), each with
  `true_for` (default-on base role types), `available_to` (overridable for those types), and
  optional `account_only: :root | :site_admin`, `account_allows: proc`, `group`, and
  `restrict_future_enrollments`.
- Base role types: AccountAdmin, AccountMembership, and the enrollment types
  (StudentEnrollment, TeacherEnrollment, TaEnrollment, DesignerEnrollment, ObserverEnrollment).
  Table `roles(id, name, base_role_type, account_id, workflow_state, root_account_id)`.
- Table `role_overrides(permission, enabled, locked, applies_to_self, applies_to_descendants,
  context_type='Account', context_id, role_id)`.
- `RoleOverride.permission_for(context, permission, role, role_context)` (`app/models/role_override.rb:192-432`):
  1. `enabled = [:self, :descendants]` if `account_allows` and `base_role in true_for`, else false.
     `locked = base_role not in available_to || !account_allows`.
  2. `account_only` restrictions force `enabled = false`.
  3. If locked, stop.
  4. Walk the account chain from site admin, through the root, down to the context account
     (`account_chain(include_site_admin: true).reverse`). Each row for `(account, role,
     permission)` sets `enabled = row.enabled ? applies_to : nil` and `locked = row.locked`.
     Walking stops on `locked`, or once enabled after passing `role_context`.
  5. `enabled_for?` (`:434-447`) adjusts the result for the context the permission is applied to.
- Account rights: `Account#set_policy` (`account.rb:1692-1740`). For every registry permission,
  grant it if any `AccountUser` of the user on that account's chain has
  `RoleOverride.enabled_for?(account, perm, au.role).include?(:self)` (`account_user.rb:176-178`).
  Any active account user also gets `read`, `read_as_admin`, `manage`, and `update` (`account.rb:1712+`).
- Course rights: per permission, an active enrollment whose role allows it, or account membership
  (`course.rb:2112-2118`, `:2316-2327`, `:2488-2508`). Then fixed rules by enrollment state:
  `read` for visible courses, students get `participate_as_student` and `read_grades`, admins get
  `manage` (`course.rb:2120-2160`).
- Caches: RoleOverride results go through RequestCache, then a LocalCache with a 300 s TTL
  (`role_override.rb:186-190`), then `Rails.cache.fetch_with_batched_keys` keyed on the account's
  `:account_chain` and `:role_overrides` batch keys. Account users go through
  `fetch_with_batched_keys` too (`account.rb:1654-1668`).

Rust needs (as data, not a port):
- A static `PermissionRegistry` table generated from `permissions_registry.rb` by a Ruby
  dump script, so it never drifts.
- `fn role_permission(chain: &[AccountId], role: &Role, perm, overrides: &OverrideIndex) -> Enabled`,
  a pure fold over the chain. Load `role_overrides` for the chain into a
  `HashMap<(AccountId, RoleId, Perm), Override>`.
- A per-model `rules: &[(Condition, &[Right])]` table. Conditions take a preloaded
  `Facts { enrollments, account_users, course_state, .. }` struct. `grants(obj, user, right)` =
  any rule that lists the right and holds. A per-request memo stands in for Rails.cache.
- Do not read Rails.cache: its entries are Marshal too. Start without a cross-request cache, or
  key one on `updated_at` like Rails does.

## 6. API conventions

- No `while(1);` prefix. No code under app/, lib/, config/ or gems/ emits it (grep). JSON goes
  through `ActiveSupport::JSON.encode(json_cast(obj))` (`application_controller.rb:2986-2995`).
- Escaping: `escape_html_entities_in_json = true` (`config/application.rb:182`) turns `<`, `>`, `&`
  into `<`, `>`, `&`. Rails also escapes U+2028 and U+2029. Oj runs in `:rails`
  mode with `:xss_safe` (`config/initializers/json.rb:20-22`).
- Times: ISO 8601 in UTC with whole seconds, `"2025-01-31T17:04:05Z"` (`json.rb:24`
  `time_precision = 0`, `config/initializers/time.rb:21-29`). Dates are `"YYYY-MM-DD"`. Time zone
  objects render as their IANA name (`time.rb:38-44`). BigDecimal renders as a float, or as a
  string when the `encode_big_decimal_as_string` config is set (`json.rb:30-39`). Accepted input
  times use `Api::ISO8601_REGEX` (`lib/api.rb:725-733`).
- Pagination (`lib/api.rb:398-530`): `per_page` defaults to 10 and is clamped to 1..100 (`:22-23,400-402`).
  Header `Link: <url>; rel="current",<url>; rel="next",...`, comma-joined with no space, in the
  order current, next, prev, first, last, listing only the rels present. Each URL is
  `base_url + "?"|"&" + query params (minus page, per_page, access_token, api_key).to_query + "&page=X&per_page=N"`.
  Links are added in priority next, last, prev, current, first until 6 KB. A page beyond the end
  of an ordinal collection returns `[]`. Bookmark pages are
  `"bookmark:" + base64url_nopad(JSON)` (`gems/bookmarked_collection/lib/bookmarked_collection/collection.rb:76-90`,
  `gems/json_token/lib/json_token.rb:27-35`). An invalid bookmark returns 400
  `{"status":"bad_request","errors":[{"page":"Invalid page; ..."}]}`.
- Errors (`application_controller.rb:2291-2325`): `{"errors":[{"message":"..."}]}`; 404 has
  `"The specified resource does not exist."`; other errors have
  `{"errors":[{"message":"An error occurred.","error_code":"<snake_status>"}]}` plus
  `error_report_id` when a report exists (`:2280-2289`). Validation errors are
  `{"errors":{"<attr>":[{"attribute","type","message"}]}}` (`lib/api/errors.rb:53-65`), or the
  `field/message/error_code` list form for RecordInvalid (`:67-77`). Unauthorized:
  `{"status":"unauthenticated"|"unauthorized","errors":[{"message":...}]}` with status 401 or 403
  (`authentication_methods.rb:413-427`).
- `include[]`: Rails array params `include[]=a&include[]=b`. Many endpoints also accept a comma
  string via `Api.value_to_array` (`lib/api.rb:713-715`). Unknown values are ignored. Each endpoint
  whitelists its own set.
- Legacy non-API `as_json` wraps the object in a root key, as in `{"course":{...}}`
  (`config/initializers/active_record.rb:298-330`). API v1 serializers (`lib/api/v1/*.rb`) do not.

Rust needs: one `ApiJson` responder (HTML-safe escaping, the stringify-ids pass, UTC second-precision
times), a `Paginator` that emits the exact Link header, one error enum mapped to these bodies, and
a query parser that accepts `include[]` arrays and comma strings.

## 7. HTML pages

Layout: `app/views/layouts/application.html.erb` plus `_head.html.erb` and `_foot.html.erb`.
What the frontend reads:

- `<head>` (`_head.html.erb`): `<html dir lang>`, fonts and preloads, the brand CSS
  `/<cdn>/dist/brandable_css/<md5|default>/variables-<md5>.css` (`application_helper.rb:692-700`,
  `lib/brandable_css.rb:263-265`), `window.CANVAS_COOKIE_CONSENT_STATE`, css bundles, then one
  inline script that sets the globals `INST`, `ENV`, `BRANDABLE_CSS_HANDLEBARS_INDEX`, and `REMOTES`.
  After it come `include_head_js` and `<script defer>` tags in order: the brand config JS,
  `/timezone/<TZ>.js` for `TIMEZONE`, `CONTEXT_TIMEZONE`, and `BIGEASY_LOCALE`, the moment locale,
  then every webpack manifest value matching `-entry-.*\.js` with `main-entry` last, with
  `crossorigin=anonymous` (`application_helper.rb:191-221`).
- `js_bundle :name` pushes `(window.bundles || (window.bundles = [])).push('name');`, or
  `window.deferredBundles`, with `<link rel=preload>` for its chunk (`application_helper.rb:223-259`).
  `ui/index.ts:78-120` loads them.
- `css_bundle :name` emits `/dist/brandable_css/<variant>/bundles/<name>-<combinedChecksum>.css`.
  The variant is `new_styles_{normal|high}_contrast[_dyslexic][_rtl]`, or `no_variables`. The checksum
  comes from `public/dist/brandable_css/brandable_css_bundles_with_deps.json` under key
  `"bundles/<name>.scss$$$$$$$$$$$<variant>"` (`application_helper.rb:267-310`).
- Manifests: webpack `public/dist/webpack-{dev|production}/webpack-manifest.json` maps a bundle name
  to a file, served at `/dist/webpack-dev/<file>` (`lib/canvas/cdn/registry/webpack.rb`). The gulp
  `public/dist/rev-manifest.json` maps a logical path to a fingerprinted one under `/dist/`
  (`lib/canvas/cdn/registry/gulp.rb`).
- Body: `<body class=...>`, `#application.ic-app`, nav header, `#wrapper`, `#main`, `#content`
  (`role=main`), `#right-side`, `#aria_alerts`, `#StudentTray__Container`, `#react-router-portals`,
  and the flash notices partial (`application.html.erb:113-333`). `_foot` adds late `ENV` merges
  (`Object.assign(ENV, ...)`), more bundles, and account JS.
- `ENV` base keys (`application_controller.rb:239-470`): `ASSET_HOST`, `active_brand_config(_json_url)`,
  `current_user_id`, `current_user_global_id`, `current_user` (avatar and display JSON),
  `current_user_roles`, `current_user_types`, `DOMAIN_ROOT_ACCOUNT_ID`, `DOMAIN_ROOT_ACCOUNT_UUID`,
  `files_domain`, `SETTINGS{...}`, `FEATURES{...}` (cached account features), `RAILS_ENVIRONMENT`,
  `PRE_COOKIE_CONSENT`, `TIMEZONE`, `CONTEXT_TIMEZONE`, `LOCALES`, `BIGEASY_LOCALE`,
  `FULLCALENDAR_LOCALE`, `MOMENT_LOCALE`, `LOCALE_TRANSLATION_FILE`, `ACCOUNT_ID`, `context_asset_string`,
  `ping_url`, `K5_*`, `use_high_contrast`, `user_cache_key` (`hmac_sha512(user.uuid)`),
  `url_to_what_gets_loaded_inside_the_tinymce_editor_css`, `active_context_tab`, and others,
  plus whatever each action adds. `INST` = `{environment, logPageViews, editorButtons, ...}`
  (`application_helper.rb:436-476`).

Minimum Rust page for the frontend to boot: the doctype and `<html dir lang>`; brand CSS; the
`ENV`, `INST`, `BRANDABLE_CSS_HANDLEBARS_INDEX` (the contents of
`public/dist/brandable_css/brandable_css_handlebars_index.json`), and `REMOTES` globals; deferred
script tags for the brand JS, the timezone files, and all `-entry-` chunks with main last;
`window.bundles.push(...)` for the page bundle; the `#application`, `#content`, `#flash_message_holder`
and `#aria_alerts` skeleton; and a valid `_csrf_token` cookie.

Rust needs: a `RevManifest` loader for all three JSON files read at boot; minijinja templates for
`_head`, `_foot`, and the layout; a typed `JsEnvBase` struct built once per request, plus
`serde_json::Value` extensions per page. The safest proof: capture `ENV` from a Rails render of
the same page and diff it key by key in a test.

## 8. delayed_jobs (inst-jobs 3.3.2)

Columns in `canvas_test`: `id bigint, priority int (0), attempts int (0), handler text, last_error text,
queue varchar NOT NULL, run_at, locked_at, failed_at, locked_by varchar, created_at, updated_at
(timestamp without tz, UTC), tag, max_attempts, strand, next_in_strand bool NOT NULL (true),
shard_id bigint, source, max_concurrent int (1), expires_at, strand_order_override int (0),
singleton varchar`. Partial index `get_delayed_jobs_index (priority, run_at, id) WHERE
queue='canvas_queue' AND locked_at IS NULL AND next_in_strand`. `failed_jobs` has the same columns
plus `original_job_id` and `requeued_job_id`, without `next_in_strand` or `max_concurrent`.

- Canvas settings (`config/initializers/delayed_job.rb:73-90`): queue `canvas_queue`, `max_attempts = 1`,
  poll sleep 2 s, `default_job_options = { current_shard: Shard.current }`. Priorities: HIGH 0,
  NORMAL 10, LOW 20, LOWER 50 (`inst-jobs lib/delayed_job.rb:4-9`).
- Strands and singletons live in DB triggers. `before_insert` takes `pg_advisory_xact_lock(half_md5_as_bigint(strand))`
  and sets `next_in_strand=false` when `max_concurrent` jobs are already next. Singletons follow the
  same pattern. An `after_delete` trigger promotes the next job. Insert with
  `ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL DO NOTHING | UPDATE ...`
  (`lib/delayed/backend/active_record.rb:61-110`).
- Claim (`active_record.rb:355-420`), one atomic statement:
  `WITH limited_jobs AS (SELECT id, ROW_NUMBER() OVER () AS row_number FROM (SELECT * FROM delayed_jobs
  WHERE run_at<=now AND locked_at IS NULL AND next_in_strand=true AND priority BETWEEN min AND max
  AND queue=$q ORDER BY priority, run_at, id LIMIT n FOR UPDATE SKIP LOCKED) t)
  UPDATE delayed_jobs SET locked_by = CASE row_number WHEN 1 THEN 'w1' ... END, locked_at = now
  FROM limited_jobs WHERE limited_jobs.id = delayed_jobs.id RETURNING delayed_jobs.*`.
  `locked_by = 'on hold'` marks held jobs, and `prefetch:<owner>` marks prefetched ones.
- Success: `DELETE` the row (`lib/delayed/worker.rb:225`). Failure (`backend/base.rb:243-281`):
  increment `attempts`. If `attempts >= max_attempts`, or the job has expired, permanently fail:
  copy it to `failed_jobs` and delete it in one transaction (`active_record.rb:616-633`). Otherwise
  set `run_at = now + attempts^4 + 5` (`base.rb:347-358`) and unlock.
- Handler format: YAML (Psych `unsafe_load`, `base.rb:386-408`). Sample from `canvas_test`:
  ```
  --- !ruby/struct:Delayed::PerformableMethod
  object: !ruby/ActiveRecord:User 5221
  method: :update_root_account_ids
  args: []
  kwargs: {}
  fail_cb:
  permanent_fail_cb:
  sender:
  sender_is_object: true
  sender_is_class: true
  ```
  An AR record serializes as the scalar `!ruby/ActiveRecord:<Class> <id>` and is re-found on load
  (`lib/delayed/yaml_extensions.rb:11-35`). `tag` = `"Class#method"`. Args can be arbitrary Ruby YAML.

Rust needs: (a) to **enqueue Ruby jobs** by inserting rows with a generated `PerformableMethod`
YAML: a small writer for `!ruby/ActiveRecord:` objects, symbols, and primitive args, plus correct
`tag`, `strand`, `singleton`, `shard_id`, and `queue` (Ruby workers run them, with no Rust
deserializer needed); and (b) for Rust-native jobs, a separate queue name (for example
`rust_queue`) using the same claim SQL and failure rules, so neither worker pool claims the
other's rows.

## Open risks

1. Session Marshal codec. The highest-effort item and a correctness trap. Bignum ids, the
   string-encoding ivars, symbol back-references, and `Time` all have to round-trip. A wrong
   write logs every user out. Mitigate with Ruby-generated fixtures in CI, or the JSON-session
   patch described in section 1.
2. Permissions breadth. 74 policies and about 160 registry permissions, with conditions that call
   model logic (enrollment dates, course state, feature flags). The data model is simple, but full
   parity is a large port. Port per route, and differential-test `grants_right?` against Rails.
3. `ENV` and layout parity. `ENV` depends on feature flags, brand config, account settings, and
   per-action keys. A missing key fails silently in the frontend. Diff against Rails output.
4. Cache coherence. Rails caches permissions, account users, and role overrides in Redis
   (Marshal values) for up to an hour, with batched-key invalidation. Rust cannot read those
   entries, so the two sides may briefly disagree after a role change. Keep Rust caches
   request-scoped at first.
5. CSRF cookie churn. Both servers re-mask `_csrf_token` on every response, so concurrent
   responses race, but any masked copy unmasks to the same raw token. Breaks only if a server
   regenerates the raw token, which happens when the cookie is blank or invalid.
6. Session write races. Rails and Rust both rewrite `_normandy_session` (refresh every 5 minutes,
   flash, `user_id`). The last writer wins, and flash or `return_to` can be lost across interleaved
   requests. The same risk exists inside Rails today.
7. The `encryption_key` and `session_secret_key` secrets must be identical on both sides (env plus
   the settings table). Rotating `previous_encryption_keys` re-hashes tokens on read, so Rust must
   do the same or leave stale hashes.
8. Unconfirmed: the dev/test `SameSite` default, and whether production installs have a
   `switchman_shards` default row (which makes global ids differ from local ids). Capture a real
   `Set-Cookie` header and run `SELECT * FROM switchman_shards` before relying on either.
