# Sign in with your own SSO (OIDC)

A self-hosted Zapp server can sign people in through your company's identity provider instead of Zapp passwords. Any OpenID Connect provider works: Keycloak, Authentik, Rauthy, Okta, Azure AD, Google Workspace.

When SSO is on:

- the sign-in page shows one **Sign in with &lt;name&gt;** button;
- email/password sign-in and registration are off;
- workspace invitations are off: everyone who signs in joins one company workspace, and who may sign in is decided at the provider;
- the browser extension, personal access tokens, MCP and share links work as before.

The desktop app does not support SSO yet.

## Configure Zapp

Set these on the server and restart it.

| Variable | Required | Value |
| --- | --- | --- |
| `ZAPP_OIDC_ISSUER` | yes | The provider's issuer URL, exactly as its discovery document states it, trailing slash included (Keycloak: `https://sso.example.com/realms/<realm>`; Rauthy: `https://sso.example.com/auth/v1/`). Must be `https` (plain `http` only for `localhost`). |
| `ZAPP_OIDC_CLIENT_ID` | yes | The client ID. |
| `ZAPP_OIDC_CLIENT_SECRET` | yes | The client secret. It never leaves the server. |
| `ZAPP_OIDC_NAME` | no | The name on the button. Default `SSO`. |
| `ZAPP_OIDC_SCOPES` | no | Default `openid email profile`. |
| `ZAPP_OIDC_WORKSPACE` | no | The name of the company workspace, created on the first sign-in. Default: `ZAPP_OIDC_NAME`. |
| `ZAPP_OIDC_ADMIN_ROLE` | no | The provider role that makes someone an admin of that workspace. Default `zapp-admin`. Everyone else is a member. Roles are synced on every sign-in; an owner is never demoted. |

If `ZAPP_OIDC_ISSUER` is set but the client ID or secret is missing, the server refuses to start.

`ZAPP_WEB_ORIGIN` must be the public address of the web app: the provider sends people back to `{ZAPP_WEB_ORIGIN}/api/v1/auth/sso/callback`.

## Configure the provider

Create a **confidential** client (with a client secret) using the authorization code flow:

- **Redirect URI:** `{ZAPP_WEB_ORIGIN}/api/v1/auth/sso/callback`
- **PKCE:** S256 (Zapp always sends it).
- **Client authentication:** client secret, *basic* (`client_secret_basic`).
- **ID token signature:** RS256. Zapp accepts no other algorithm.
- **Claims in the ID token:** `sub`, `email`, `email_verified`, and `name`. The roles go in `roles`, `realm_access.roles` or `resource_access.<client id>.roles`.

**Keycloak:**

1. Create the role `zapp-admin` (realm or client role) and give it to the people who should administer the workspace.
2. Under *Client scopes → roles → Mappers*, turn on **Add to ID token** for the realm roles and client roles mappers. Keycloak leaves this off by default, and without it everyone becomes a member.

**Rauthy:** set the client's ID token algorithm to RS256. Roles arrive in the top-level `roles` claim.

## Security checklist

- **Do not let users change their own email at the provider.** In Keycloak, turn off *Edit username* and keep the email read-only in the user profile. The email links a provider account to an existing Zapp account the first time it signs in.
- Keep self-registration off, or require email verification. Zapp never links an existing account to a provider identity whose email is not verified (`email_verified: false`).
- An account already linked to one provider identity is never moved to another. To change it, an admin removes the `sso` field from the user in the database.

## Removing someone

Disabling a user at the provider stops new sign-ins, but **not what they already hold in Zapp**:
- their web and extension sessions (up to 24 hours);
- their personal access tokens, which may never expire (used for MCP and the Playwright reporter).

To cut their access at once:
1. Remove them from the company workspace in Zapp (Workspace settings → Members). They cannot rejoin, because they can no longer sign in.
2. Revoke their tokens. Today this is done in the database: delete their documents in `user_sessions` and `api_tokens` (`userId` = their Zapp user id).

## The company workspace's owner

When the company workspace has no owner, the next person to sign in with the admin role becomes its **owner**. Owners can change roles and delete the workspace in Zapp. That ownership lasts only while the provider says they are an admin: if they sign in without the role, they become a member, and the next admin to sign in becomes owner. An owner set by hand in the database (`role: "owner"` in `workspace_members`, without `ssoOwner`) stays owner whatever the provider says. Zapp has no ownership transfer yet.

Changing `ZAPP_OIDC_ISSUER` (or `ZAPP_KRATOS_PUBLIC_URL`) after people have signed in is not supported: the URL identifies their accounts, so everyone would be refused and a second company workspace created.

## How accounts are matched

On each sign-in, Zapp looks for the account:

1. by the provider identity (issuer + subject);
2. if there is none, by email. The account is then linked, and its old password is removed;
3. if there is none, a new account is created.

The email in Zapp follows the provider, unless another account already uses the new email.

Turning SSO off after people have signed in through it is not supported, because their accounts have no password.

## Sign-in errors

When sign-in fails, people land on `/login?error=<code>`, which explains the problem. The cause is written to the server log.

| Code | Meaning |
| --- | --- |
| `sso_cancelled` | The user cancelled at the provider. |
| `sso_expired` | The sign-in took longer than 10 minutes, or the link was used twice. |
| `sso_account_linked` | The email belongs to an account linked to another identity. |
| `sso_email_unverified` | The provider has not verified the email. |
| `sso_failed` | Anything else, such as the provider being unreachable or the ID token being rejected. |

## Ory Kratos instead of OIDC

Zapp can also use [Ory Kratos](https://www.ory.sh/kratos/) directly. Registration, sign-in, email verification, password recovery and password change all run on Zapp's own pages, styled like the rest of Zapp, and Kratos stores the accounts. Set **either** the OIDC variables **or** these; setting both stops the server.

| Variable | Required | Value |
| --- | --- | --- |
| `ZAPP_KRATOS_PUBLIC_URL` | yes | Kratos' public API, as the browser reaches it, for example `https://sso.example.com`. Must be `https` (plain `http` only for `localhost`). |
| `ZAPP_KRATOS_WORKSPACE` | no | The company workspace name. Default `Zapp`. |
| `ZAPP_KRATOS_ADMIN_ROLE` | no | The value in an identity's `metadata_public.roles` that makes someone an admin. Default `zapp-admin`. Only the Kratos admin API can set it. |

Kratos needs:

- **UI URLs** on the Zapp web app:

  | Flow | URL |
  | --- | --- |
  | login | `/auth/login` |
  | registration | `/auth/registration` |
  | verification | `/auth/verification` |
  | recovery | `/auth/recovery` |
  | settings | `/auth/settings` |
  | error | `/auth/error` |

- `allowed_return_urls` that include the web app's origin.
- **CORS** on the public API for the web app's origin, with credentials, methods `GET`/`POST` and headers `Content-Type`/`Accept`. The pages call Kratos from the browser and submit as JSON.
- **The web app and Kratos on the same site**, for example `zapp.example.com` and `sso.example.com`, with the session cookie's domain set to the parent domain. The Zapp server reads the `ory_kratos_session` cookie (it must keep that name) and asks Kratos `/sessions/whoami` who it belongs to.
- **An identity schema** with `traits.email` (the login identifier, and verifiable) and, optionally, `traits.name`.
- `logout.after` / `default_browser_return_url` set to the web app's `/login`.

**Everyone who registers at Kratos and verifies their email becomes a member of the company workspace.** A member can open every report that isn't restricted. Without a verified email, Zapp refuses the sign-in. If registration should not mean membership, turn registration off in Kratos and create accounts with the admin API.

Signing out of Zapp also signs out of Kratos.

**The shared cookie.** Every host under the cookie's domain receives the Kratos session cookie.
- **Origin check.** The exchange only accepts requests whose `Origin` is the web app's. That stops other pages from triggering it in the visitor's browser (CSRF), but not a server on a sibling host replaying a cookie it received.
- **Two session cookies.** A request carrying two session cookies is refused. This stops a sibling host from planting its own cookie next to the visitor's.
- **Extension handoff.** In Kratos mode the browser extension is only connected after the person confirms which account it gets.
- **Recommended:** keep the cookie's domain as narrow as possible, for example put Kratos and Zapp under `*.zapp.example.com`, and do not run untrusted sites on sibling hosts.

## Not yet tested here

These have been checked against stand-ins for the provider and for Kratos, but not yet against a real deployment:

- a real Keycloak (or Rauthy) instance;
- a real Kratos instance;
- connecting the browser extension to a server with SSO or Kratos on.
