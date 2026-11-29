import { request } from "@/lib/api";
import type { Session } from "./session";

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
