import { useQuery } from "@tanstack/react-query";
import { request } from "@/lib/api";
import type { Session } from "./session";

/** How this server signs people in: passwords, the company's OIDC SSO, or Ory Kratos on Zapp's own pages. With
 * either of the last two, passwords and invitations in Zapp are off. */
export type AuthConfig = { password: boolean; sso: { name: string } | null; kratos: { url: string } | null };

export function getAuthConfig(signal?: AbortSignal) {
  // Servers from before SSO send no `auth`: they sign in with passwords.
  return request<{ auth?: Partial<AuthConfig> }>("/config", { signal })
    .then(({ auth }) => ({ password: auth?.password ?? true, sso: auth?.sso ?? null, kratos: auth?.kratos ?? null }));
}

/** Trades the browser's Kratos session for a Zapp session. Rejects with 401 when there is no Kratos session. */
export function exchangeKratos() {
  return request<Session>("/auth/kratos/exchange", { method: "POST", body: {} });
}

export function useAuthConfig() {
  return useQuery({ queryKey: ["auth-config"], queryFn: ({ signal }) => getAuthConfig(signal), staleTime: Infinity, retry: 1 });
}

/** A path on this site, or `/`: never another origin, so the SSO round trip cannot be an open redirect. */
export function safeReturn(path: unknown) {
  return typeof path === "string" && path.startsWith("/") && !path.startsWith("//") && !path.startsWith("/\\")
    && path.length <= 2048 && !/[\u0000-\u001f\u007f]/.test(path) ? path : "/";
}

/** Where the SSO button goes: the server sends the browser on to the provider, then back to `back`. */
export function ssoStartUrl(back: string) {
  return `/api/v1/auth/sso/start?return=${encodeURIComponent(safeReturn(back))}`;
}

/** Trades the one-time code the SSO callback put in the URL for a session. */
export function exchangeSso(code: string) {
  return request<Session>("/auth/sso/exchange", { method: "POST", body: { code } });
}

type Credentials = { email: string; password: string };

export function authenticate(mode: "login" | "register", credentials: Credentials) {
  return request<Session>(`/auth/${mode}`, { method: "POST", body: credentials });
}

// A separate session for the browser extension, so signing out of either one leaves the other alone.
export function extensionSession(token: string) {
  return request<Session>("/auth/extension-session", { method: "POST", token });
}

/** Changes your profile. Each field is optional and an empty string clears it. `avatar` is a small WebP or PNG data URL. */
export function updateProfile(token: string, changes: { name?: string; color?: string; avatar?: string }) {
  return request<Session["user"]>("/me", { method: "PATCH", token, body: changes });
}

export function logout(token: string) {
  return request<void>("/auth/logout", { method: "POST", token });
}
