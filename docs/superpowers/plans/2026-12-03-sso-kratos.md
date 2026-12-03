# Ory Kratos Sign-in Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** When `ZAPP_KRATOS_PUBLIC_URL` is set, people register, sign in, verify their email and recover their password on Zapp's own pages, backed by Ory Kratos. Password sign-in and invitations in Zapp itself are off, as in OIDC mode.

**Architecture:**
- The web app runs Kratos *browser* flows from its own pages (`/auth/login`, `/auth/registration`, `/auth/verification`, `/auth/recovery`, `/auth/settings`, `/auth/error`). It fetches each flow with `credentials: 'include'`, renders `flow.ui.nodes`, and submits as JSON with `fetch`. This keeps the CSP's `form-action 'self'`.
- Once Kratos has a session, the web calls `POST /api/v1/auth/kratos/exchange`. The server reads the `ory_kratos_session` cookie, asks Kratos `/sessions/whoami`, and turns the identity into a normal `zs_` session through the same account linking and company workspace code as OIDC.

**Tech Stack:** Rust (axum, reqwest), React + TanStack Router/Query.

**Spec:** this plan; Dimas chose "just build it" over a separate design. Builds on `docs/superpowers/specs/2026-12-03-sso-oidc-design.md` (account and workspace rules) and on the decisions crikket-ed relayed from Dimas on 3 Dec 2026.

## Decisions (Dimas)
- Kratos and OIDC live side by side. Env picks one. If both `ZAPP_OIDC_ISSUER` and `ZAPP_KRATOS_PUBLIC_URL` are set, the server refuses to start.
- The first admin to sign in becomes owner of the company workspace. This applies to OIDC and Kratos alike, and fixes the review finding I3.
- Accounts are linked by email only when Kratos marks the address `verified: true`.
- `exchange` requires `Origin == ZAPP_WEB_ORIGIN`, because the Kratos cookie is sent to every `*.dimsmaul.my.id`.

## Calls (Claude's, correctable)
1. **Env:**

   | Variable | Required | Default |
   | --- | --- | --- |
   | `ZAPP_KRATOS_PUBLIC_URL` | yes | – |
   | `ZAPP_KRATOS_WORKSPACE` | no | `Zapp` |
   | `ZAPP_KRATOS_ADMIN_ROLE` | no | `zapp-admin` |

   The URL must be https, except localhost. No admin API is needed.
2. **Roles come from `identity.metadata_public.roles`** (an array). Only the Kratos admin API can write it; users cannot.
3. **Kratos identity key:** `sso.issuer = <public url>`, `sso.subject = identity.id`.
4. **`/config` adds `auth.kratos: { url }`.** For OIDC it stays `auth.sso: { name }`.
5. **The Zapp `/login` page in Kratos mode:**
   - first it tries the exchange quietly, so someone already signed in to Kratos goes straight through;
   - otherwise it offers **Sign in** (`/auth/login`) and **Create an account** (`/auth/registration`), carrying the return path, so the extension handoff keeps working.
6. **After the Kratos login or registration**, the browser lands on `/auth/session?return=<path>`, which runs the exchange and stores the session.
7. **Sign out** ends the Zapp session, then the Kratos session (`/self-service/logout/browser`).
8. **Kratos config changes are sent to crikket-ed, not applied here.**

## Tasks
1. **Server, provider switch.**
   - `External { Oidc(SsoConfig), Kratos(KratosConfig) }`, read by `External::from_env()`; both set → error.
   - `router_with(db, storage, Option<External>)`.
   - `sign_in` takes a `Company { issuer, workspace, admin_role }`.
   - The first admin is promoted to owner.
   - Tests: the config unit tests; the account test extended with the owner promotion.
2. **Server, Kratos exchange.**
   - `kratos_identity(whoami: &Value, ...) -> Option<Identity>` (pure, unit-tested: verified, unverified, roles, inactive session).
   - `POST /api/v1/auth/kratos/exchange`: Origin check, cookie forwarded to whoami, then `sign_in` and `start_session`.
   - Integration test against a stand-in whoami: missing or wrong Origin → 403, no cookie → 401, valid → session, unverified address against an existing account → 403 `EMAIL_UNVERIFIED`.
3. **Web.**
   - `/config` reading;
   - the login page in Kratos mode;
   - the `/auth/*` flow pages (a node renderer, JSON submit, and handling of 400/410/422 and `continue_with`);
   - `/auth/session`;
   - sign-out;
   - invitations hidden.
   - Tests: bun tests for the return-to and node helpers, and a browser check against a stand-in Kratos.
4. **Docs and Kratos config for crikket-ed**, then a final review.
