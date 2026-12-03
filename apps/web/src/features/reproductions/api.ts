import { request } from "@/lib/api";

export type Header = { name: string; value: string };

/** A value from an earlier response that this request sent back: `original` is what the recording had. */
export type Binding = { from: string; path: (string | number)[]; original: string };

export type Step = {
  id: string;
  enabled: boolean;
  /** When the call started in the recording, and how long it took (null when unknown). They keep the replay on the same timeline. */
  offsetMs: number;
  durationMs?: number | null;
  method: string;
  url: string;
  headers: Header[];
  /** The request body as text (JSON). Empty when none was captured. */
  body: string;
  /** Why the body is empty although the request had one, for example "Only JSON bodies are captured." */
  bodyNote?: string;
  /** The status code the recording saw. */
  status: number | null;
  bindings: Binding[];
  /** The origin of the page that made the call. Header overrides may go there; older reproductions lack it. */
  pageOrigin?: string;
};

export type ReproductionSummary = { id: string; name: string; reportId: string; action: string; stepCount: number; createdAt: string };
export type Reproduction = ReproductionSummary & { targetOrigin: string; steps: Step[]; headers: Header[] };

export function listReproductions(token: string, signal?: AbortSignal) {
  return request<{ items: ReproductionSummary[] }>("/reproductions", { token, signal });
}

export function getReproduction(token: string, id: string, signal?: AbortSignal) {
  return request<Reproduction>(`/reproductions/${encodeURIComponent(id)}`, { token, signal });
}

export function createReproduction(token: string, input: { name: string; reportId: string; action: string; steps: Step[] }) {
  return request<Reproduction>("/reproductions", { method: "POST", token, body: input });
}

export function updateReproduction(token: string, id: string, changes: Partial<Pick<Reproduction, "name" | "targetOrigin" | "steps" | "headers">>) {
  return request<Reproduction>(`/reproductions/${encodeURIComponent(id)}`, { method: "PATCH", token, body: changes });
}

export function deleteReproduction(token: string, id: string) {
  return request<void>(`/reproductions/${encodeURIComponent(id)}`, { method: "DELETE", token });
}
