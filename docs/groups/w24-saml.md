# Wave 24: SAML

Area: SAML login, single logout, the signed AuthnRequest and SP
metadata (`routes/auth/saml*.rs`, the SAML arms of `login.rs`).
These routes proxied to Rails because no crate could check XML
signatures.

## Counts

- `Fallback(` in `saml.rs`: 7 before, 0 after.
- `Fallback(` in the SAML paths of `login.rs`: 5 before, 0 after
  (`login.rs` total 15 -> 10; the 10 left are not SAML).
- New narrow pre-write fallbacks: 7, listed under Left
  (`saml_login.rs` 5, `saml_slo.rs` 2).
- Proxied: 0 in and out of the check suite before (cp23) and
  after.

## Commits

- 0dcfa84f88b lock: add pure-Rust XML-DSig crates for SAML
- 44a9edc2c10 lock: drop EC crates from canvas-xmlsec
- 5be3c6cae04 xmlsec: pure-Rust XML-DSig/XML-Enc for SAML
- 2be2f92e2c7 auth: serve SAML login and single logout in Rust

## Crates added

New workspace crate `canvas-xmlsec` (`rust/crates/xmlsec`). It has no
C or openssl bindings and builds on the static musl gate profile.

- Direct dependencies: aes, aes-gcm, cbc, der, roxmltree, rsa, sha1,
  sha2, spki, subtle, x509-cert, base64.
- Transitive dependencies: aead, ctr, ghash, polyval,
  universal-hash, opaque-debug, der_derive, flagset.

## Changed

### canvas-xmlsec

The crate matches the saml2 gem 3.3.1 (nokogiri + xmlsec1) exactly:
it accepts and rejects the same messages.

- Exclusive and inclusive C14N, checked against libxml2 on a
  144-case corpus.
- The SAML schema subset the gem validates, checked on a 90-case
  corpus.
- Enveloped signatures with ID resolution that resists XML
  signature wrapping (XSW). Digests are SHA-1 and SHA-256;
  signatures are RSA-SHA1 and RSA-SHA256.
- EncryptedAssertion: RSA-OAEP / RSA 1.5 key transport, with
  AES-CBC or AES-GCM content.
- `Response#validate` in the gem's order: schema, time, issuer,
  signatures, decrypt, status, conditions. 54-case corpus.
- `metadata.rs`: `idp_metadata`, which uses the stored metadata when
  it is schema-valid (a group is resolved by `idp_entity_id`) and
  otherwise builds synthetic metadata from the columns. It keeps the
  gem's CertificateError and NoMethodError raises.
- `slo.rs`:
  - parses LogoutRequest and LogoutResponse, checks their schema and
    signature;
  - builds both messages byte-for-byte like the gem, including
    libxml2 escaping and the trailing newline.
- `keys.rs`: `sign_rsa` (PKCS#1 v1.5).

### Routes

- `saml_binding.rs`: HTTP-Redirect encode and decode, plus
  HTTP-POST decode. Details:
  - strict base64, raw inflate, and the 1 MB limit;
  - the SigAlg query signature, including the gem's raw query
    parameter quirk;
  - private keys and certificates from `config/saml.yml`;
  - the gem's error answers: InvalidMessage gives 400 with plain
    text, CertificateError gives 422.
- `saml_login.rs`: `create`. It covers the AAC lookup by issuer,
  `valid_response?`, `collect_response`, the unique id (login
  attribute, strip domain), one-time use (`SET NX EXAT`), session
  reset, the SAML session keys, return_to, `successful_login`, and
  the unknown-user and error flashes.
- `saml_slo.rs`: `destroy` over POST and GET.
  - Signature rules: a POST LogoutRequest always needs a signature;
    a GET one needs a query signature when certificates are on
    file.
  - Honors `ignore_slo_schema_errors`.
  - LogoutResponse handling.
  - LogoutRequest handling: the response is encoded before the
    logout writes.
  - The SAML arm of `user_logout_redirect`.
- `saml.rs`:
  - SP metadata: KeyDescriptors from config, AttributeConsumingService
    per federated attribute set, and the contact.
  - `new`: a signed AuthnRequest to the SSO endpoint (ForceAuthn,
    `debug_authn_request`).
  - Responses that write no session set no `log_session_id`.

## Gates

- Gate 1 (`rust/scripts/w24-saml/run.sh`, fake IdP fixtures from
  `gen.rb`): 47 of 47 identical, Rails vs Rust, all served by Rust.
  Cases:
  - responses: signed, signed assertion, encrypted assertion, wrong
    cert, tampered NameID and digest, XSW, expired, wrong audience,
    unsigned, unknown issuer, Responder status, unknown user,
    one-time-use replay, corrupt and non-base64 input, RelayState;
  - LogoutRequest (signed, unsigned, bad signature, other NameID)
    and LogoutResponse (ok, failed, unknown issuer) over POST and
    GET;
  - metadata, `new`, and logout redirect for a SAML session.
- Gate 2 (SLOT=1, external vs rust):

  | Spec | external | rust |
  |---|---|---|
  | integration/login_spec.rb | 10 ex, 8 fail | 10 ex, 8 fail |
  | controllers/login/saml_controller_spec.rb | 61 ex, 0 fail | 61 ex, 0 fail |
  | controllers/login_controller_spec.rb | 32 ex, 6 fail | 32 ex, 6 fail |
  | integration/account_spec.rb | 4 ex, 1 fail | 4 ex, 1 fail |

  The same examples fail in both modes. The failures come from the
  external server setup (the host name in entity ids, CAS and
  logout-landing session state), not from SAML.
- Gate 4 (`/scratch/wave24/saml/mutant-digest.patch`, which ignores a
  Reference digest mismatch in `dsig.rs`): caught, 46 of 47. Under
  the mutant, `tampered NameID` logs in the forged user, which gives
  a login_success redirect, an audit row, and a pseudonym login.
  The first run was not caught: the forged NameID named no seeded
  user, so it reached the unknown-user path, which also answers 302
  /login. `w24saml.rb` now seeds that user. With that seed, the clean
  binary still gives 47 of 47. The tampered digest and XSW cases stay
  the same under this mutant. A changed DigestValue breaks the
  SignedInfo signature, and XSW is stopped by ID resolution.
- Write-safety: `saml.rs` went from 10 flags to 5. The 5 left are
  older flags in `idp_discovery_with_id`. `saml_login.rs`,
  `saml_slo.rs` and the SAML code in `login.rs` have no flags.

## Known divergences

All of these are rejections of input that the gem would have to
handle with libxml2/xmlsec1 features that were not ported:

- A DTD is refused.
- A document that is not UTF-8 is a corrupt message.
- An unbound namespace prefix is a corrupt message.
- XPointer and XSLT transforms are rejected.
- 3DES and DSA are not supported.
- The deflate bytes of a redirect come from flate2, not Ruby
  zlib. Both use the zlib backend at best compression.

## Left

These paths go to Rails before any write:

| Path | Why | Owner |
|---|---|---|
| Provider debugging (create, LogoutResponse) | Needs the Nokogiri re-serialization of the debug log | provider debugging owner |
| JIT provisioning and federated attributes | Shared delegated provisioning, the same as OIDC and CAS | delegated provisioning owner |
| Parent registration (login, logout) | ExternalAuthObservation / complete_parent_registration | parent registration owner |
| RelayState for a trusted domain | Shared delegated login, the same as OIDC | delegated login owner |
| record_saml_certificates | Synthetic metadata regeneration on login | SAML follow-up |
