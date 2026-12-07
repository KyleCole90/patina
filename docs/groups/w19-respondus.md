# w19 respondus (slot 3)

The Respondus SOAP endpoint (`POST /api/respondus/soap`,
`gems/plugins/respondus_soap_endpoint`) is now served by Rust. It was
proxied whole: 28 check-suite hits in cp18. Rust now serves 25 of them, and
the 3 QTI imports are proxied.

## What changed

| SHA | What |
|---|---|
| d20a93ca3e0 | `ctx::middleware_root`: the test clock and the domain root account for Rack-level endpoints, which have no session or user |
| 5a0ca0a717b | `routes/respondus` (`soap.rs` parser and writer, `context.rs` signed session, `respondus.rs` the API), `db::respondus_rows`, and `rust/scripts/respondus/` (gate 1) |

How the port matches Rails:

- **Transport.** The route is registered for every method.
  - A plugin that is not enabled (`settings[:enabled] == "true"`) falls back.
  - A method other than POST gets soap4r-middleware's 405: `Allow: POST`, an empty `text/plain` body.
  - The response Content-Type echoes `parse_media_type`'s charset. `application/soap+xml` gives `charset=""` and a quoted `"UTF-8"` loses its quotes.
  - A non-UTF-8 charset, body or XML declaration falls back.
- **Parsing (roxmltree).** soap4r routes by the body element's qname and ignores SOAPAction, and its params are positional.
  - Param types: `xsd:string` and untyped give a String, `xsi:nil` gives nil, `base64Binary` is strictly decoded.
  - Multi-refs: the spec driver passes one frozen `""` for several params, so soap4r writes one `id=` element after the operation and points to it with `href="#id"`. Rust resolves these; a missing or unused target falls back.
  - Everything else falls back before any write: DOCTYPE, CDATA or comments, mixed content, unknown attributes, `xsd:int`, unknown operations, malformed XML.
- **Output.** soap4r's exact bytes: indentation, `xsi:nil` for nil, `n1:NVPairList` items, `xsd:int` for an Integer `itemID`, and its escaping (`&apos;` and `&#xd;`, non-ASCII raw).
- **`load_user`.**
  - Password login: PseudonymSession within the root account, through the existing `crypto` and `audit_login_registry` helpers. Its writes match Rails: `failed_login_count`, the Redis login registry, and the user's time zone when it is unset.
  - `oauth_access_token` login: `access_tokens::touch`.
  - A failed login answers "Access token required" when the account's first active provider is delegated, and "Invalid credentials" otherwise.
  - Falls back before any write: LDAP, a password that needs a rehash, `persist_inferred_authentication_providers`, unregistered users, non-ASCII logins.
  - Every read and fallback decision is made before the login writes; `write-safety/check.py` is clean.
- **Context.** Rails 8 `MessageVerifier` (SHA1, `Canvas::Security.encryption_key`) over a Marshal hash, through `canvas_core::marshal`.
  - A tampered or garbage context gives "Invalid context".
  - A context for another user gives "Invalid context".
  - Marshal links and a `_rails` metadata envelope fall back.
- **Stale `@user`.** The servant is a process singleton, so IdentifyServer reports the user that process last loaded. A per-process static emulates this. It is also set when a request falls back after its login, because Rails loads the user before reaching the same point.
- **Operations.**
  - ValidateAuth.
  - GetServerItems: courses from `cached_currentish_enrollments` with the admin types, in the same heap-order SQL; quizzes ordered by lock_at, title, id; banks unordered as in Rails.
  - SelectServerItem.
  - PublishServerItem and ReplaceServerItem: polling a pending ContentMigration, plus the type, upload and selection errors.
  - Wrong arity and other StandardErrors give "Server failure".
  - Starting a real QTI import falls back.
  - The `NotImplementedError` ops (a soap4r fault, a 500) fall back.

## Gates

- **Gate 1** (`rust/scripts/respondus/run.sh`, slot 3): HTTP status, headers and byte-exact body, plus a full `public` DB diff and the Redis login keys. Every SOAP action is covered logged in, with bad or unknown credentials, by OAuth token, delegated and CAS-only, with tampered, foreign and odd contexts, and in transport and param edge cases.
  - Result: 104 of 104 identical, 94 of them served by Rust.
  - `publish import` once showed a wall-clock `courses.updated_at` on the first request after a Rails restart. Both sides were proxied there, and it was identical on 3 reruns.
  - With the plugin disabled, Rust proxies everything. A Rails process that has already served the endpoint stays set up, which is Rails' own behaviour.
- **Gate 2** (`respondus_endpoint_spec.rb`, both modes): 12 examples, the same 3 failures in external and Rust mode with identical messages. Those 3 stub ContentMigration inside the spec process, which an external server cannot see.
  - Rust mode served 25 of 28 requests. The 3 proxied ones were "respondus QTI import".
- **Gate 4** (`gate4.sh`): the mutation makes IdentifyServer ignore the last loaded user. Gate 1's identify flows went 0 of 12 identical.
- `cargo test -p canvas-web --lib -- respondus table_tests`: 8 passed.

Counts:
- `Fallback(` sites: 6,903 at d603baf3b80, then 6,966 with this work (+63). The whole-route proxy became narrow per-case fallbacks.
- Proxied respondus hits in the spec run: 28 → 3.

## Left

- **QTI import (PublishServerItem / ReplaceServerItem with real data).** It creates an Attachment and a ContentMigration and queues the QTI converter job. This needs the attachment store plus a delayed-job enqueue that matches Rails, and gate 2's 3 hits are this path.
- **LDAP logins and password rehash.** Both fall back, unchanged.
- **`openid_configuration` body (9 hits).** Not started. It needs:
  - `Lti::VariableExpander.expansion_keys`, about 300 keys in registration order;
  - `SecurityController.messages_supported`, which is flag-dependent;
  - the notice types and `TokenScopes.public_lti_scopes_urls_for_account`, which are also flag-dependent;
  - `Lti::Oidc.auth_domain`.

  These would be generated tables that drift with Rails, so they are worth a dedicated pass with a fixture dumped from Rails.
- **`GET /courses/:id/assignments/:id/submissions.json?zip=1` (12 hits).** Not started. `generate_submission_zip` creates a to-be-zipped Attachment and queues ContentZipper, so it needs the same enqueue as the QTI import.
