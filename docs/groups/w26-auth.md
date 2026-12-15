# Wave 26 auth

`Fallback(` fell from 37 to 0 in `web/src/routes/auth/` and from 1 to 0
in `web/src/vault.rs`. No auth sites remain.

- 1d8e1f6310f and 67825922615 add the `p521` crate and verify ES512.
  Rails rejects Ed25519 as an unknown key type. Rust follows that result.
- d99cb99188e preserves nested and numeric claims through cookie reload
  and logout. 0dd816e3cab shares AWS signing for Vault IAM and SNS.
- 7d53deb5bd9 handles anonymous module progress. ea7360f965c covers login,
  logout, seven OAuth providers and confirmation after key deletion.
- 537d192aa52 handles password dictionaries, form errors and deletion.
  79cd77340cb implements client credentials with scopes and audiences.
- da098c00413 covers remote metadata, discovery, refresh, SAML provisioning,
  certificates, Redis debugging and logout. Both Rails parent-registration
  entry points raised `can't dump IO` before saving an observer session.
- e01ca7fe233 and 8c4008c2af7 add fixtures and isolated provider servers.
  d1cfd057256 waits for LinkedIn creation before reading the provider ID.
  2b8d423b5cb waits for registration headings and 435822378f5 waits for
  provider form navigation. The focused examples passed in both modes.

Gate 1 compared HTTP and database rows on slot 9 with no proxy requests.
The 93 cases cover 20 web logins and pseudonyms, 18 grants, 12 OIDC,
18 OAuth, 10 SAML and 15 metadata cases. Gate 2 ran 480 examples across
34 files in both modes. Rust passed all 480 with no proxy requests.
Rails passed the initial run and the focused 106-example retry after
intermittent Selenium failures. The metadata fixes were retested with
the 15 comparisons and the 106 examples. Six route and key tests passed
before the rebase. Gate 4 detected the ES512 mutation on the valid login.

The fixtures did not exercise UK federation signatures, InCommon MDQ
or a configured InstAccess service token. The unconfigured service case
matched Rails' 500 response.
