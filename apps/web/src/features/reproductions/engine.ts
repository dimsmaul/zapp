import { type ReportAccess, type TimelineEvent, getNetworkRequest, listEvents } from "../reports/api";
import type { Binding, Header, Step } from "./api";

/** A click's API calls happen right after it; later calls belong to the next action or to background polling. */
const WINDOW_MS = 15_000;
const MAX_STEPS = 100;
/** Shorter values (ids like "1", words like "true") would match far too much to be treated as the same value. */
const MIN_VALUE_LENGTH = 4;
const REDACTED = "[REDACTED]";
// Set by the HTTP client itself, or HTTP/2 pseudo-headers.
const SKIPPED_HEADERS = /^(host|content-length|connection|accept-encoding|transfer-encoding|:.*)$/i;

type Part = Record<string, unknown> | undefined;
type Path = (string | number)[];

// ---- Building a reproduction from a recording ----

function isCall(event: TimelineEvent) {
  const type = String(event.data?.resourceType ?? "").toLowerCase();
  return event.category === "network" && (type === "xhr" || type === "fetch");
}

async function callsBetween(reportId: string, access: ReportAccess, from: number, to: number, signal: AbortSignal) {
  const calls: TimelineEvent[] = [];
  let cursor: string | null = null;
  do {
    const page = await listEvents(reportId, "network", access, cursor, signal);
    for (const event of page.items) if (event.offsetMs >= from && event.offsetMs < to && isCall(event)) calls.push(event);
    const last = page.items.at(-1);
    cursor = last && last.offsetMs >= to ? null : page.nextCursor;
  } while (cursor && calls.length < MAX_STEPS);
  return calls.slice(0, MAX_STEPS);
}

function bodyText(body: { state?: string; reason?: string; value?: unknown } | undefined) {
  if (body?.state === "captured" || (body && body.value !== undefined && !body.state)) {
    return { text: typeof body.value === "string" ? body.value : JSON.stringify(body.value, null, 2) };
  }
  if (!body || body.state === "empty" || body.state === "unavailable") return { text: "" };
  if (body.state === "truncated") return { text: "", note: "The body was too large to capture." };
  return { text: "", note: body.reason === "binary" ? "Binary data is not captured." : "Only JSON bodies are captured." };
}

/** The scalar values in a JSON document, with where each one sits. */
function leaves(value: unknown, path: Path = [], found: { path: Path; text: string }[] = []) {
  if (Array.isArray(value)) value.forEach((child, index) => leaves(child, [...path, index], found));
  else if (value && typeof value === "object") for (const [key, child] of Object.entries(value)) leaves(child, [...path, key], found);
  else if ((typeof value === "string" || typeof value === "number") && String(value).length >= MIN_VALUE_LENGTH && value !== REDACTED) {
    found.push({ path, text: String(value) });
  }
  return found;
}

const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
// The value must stand alone, so "1234" is not found inside "12345".
const standalone = (value: string) => new RegExp(`(?<![\\w.-])${escapeRegExp(value)}(?![\\w.-])`, "g");

const requestText = (step: Pick<Step, "url" | "headers" | "body">) => [step.url, ...step.headers.map((header) => header.value), step.body].join("\n");

/**
 * Finds the values a request took from an earlier response (an id from a create call used in the next call's URL, say),
 * so a replay sends the new id instead of the recorded one.
 */
export function bindingsFor(step: Step, earlier: { id: string; response: unknown }[]) {
  const text = requestText(step);
  const bindings: Binding[] = [];
  const seen = new Set<string>();
  for (const source of [...earlier].reverse()) {
    for (const { path, text: original } of leaves(source.response)) {
      if (seen.has(original) || !standalone(original).test(text)) continue;
      seen.add(original);
      bindings.push({ from: source.id, path, original });
    }
  }
  return bindings;
}

/** Collects the API calls an action made, from the action's time until the next action (at most 15 seconds). */
export async function buildSteps(reportId: string, access: ReportAccess, startMs: number, nextActionMs: number | null, signal: AbortSignal) {
  const end = Math.min(nextActionMs ?? Infinity, startMs + WINDOW_MS);
  const calls = await callsBetween(reportId, access, startMs, end, signal);
  const details = await Promise.all(calls.map((call) => getNetworkRequest(reportId, call.id, access, signal)));
  const steps: Step[] = [];
  const earlier: { id: string; response: unknown }[] = [];
  details.forEach((detail, index) => {
    const request = detail.details?.request as Part;
    const response = detail.details?.response as Part;
    const { text, note } = bodyText(request?.body as never);
    const status = typeof response?.status === "number" ? response.status : null;
    const step: Step = {
      id: calls[index].id,
      enabled: true,
      offsetMs: calls[index].offsetMs,
      method: String(request?.method ?? calls[index].data?.method ?? "GET").toUpperCase(),
      url: String(request?.url ?? calls[index].data?.url ?? ""),
      headers: Array.isArray(request?.headers) ? (request.headers as Header[]) : [],
      body: text,
      ...(note ? { bodyNote: note } : {}),
      status,
      bindings: [],
    };
    step.bindings = bindingsFor(step, earlier);
    const responseBody = response?.body as { state?: string; value?: unknown } | undefined;
    if (responseBody?.state === "captured" || responseBody?.value !== undefined) earlier.push({ id: step.id, response: responseBody.value });
    steps.push(step);
  });
  return steps;
}

// ---- Running a reproduction ----

export type StepResult = {
  status?: number;
  ms?: number;
  body?: string;
  /** What went wrong, or what was left as recorded. */
  error?: string;
  notes: string[];
};

export type RunOptions = { targetOrigin: string; headers: Header[] };

function valueAt(value: unknown, path: Path) {
  let current = value;
  for (const key of path) current = (current as Record<string | number, unknown> | null | undefined)?.[key];
  return current;
}

/** Sends the request to `targetOrigin` instead of where it was recorded, when one is set. */
export function retarget(url: string, targetOrigin: string) {
  if (!targetOrigin) return url;
  try {
    const original = new URL(url);
    const target = new URL(targetOrigin);
    return `${target.origin}${original.pathname}${original.search}${original.hash}`;
  } catch {
    return url;
  }
}

export function prepare(step: Step, options: RunOptions, responses: Map<string, unknown>) {
  const notes: string[] = [];
  let { url, body } = step;
  const headers = step.headers.map((header) => ({ ...header }));
  for (const binding of step.bindings) {
    const fresh = valueAt(responses.get(binding.from), binding.path);
    if (fresh === undefined || fresh === null) { notes.push(`${binding.path.join(".")} was not in the earlier response; kept the recorded value.`); continue; }
    const pattern = standalone(binding.original);
    url = url.replace(pattern, () => encodeURIComponent(String(fresh)));
    body = body.replace(pattern, () => (typeof fresh === "string" ? JSON.stringify(fresh).slice(1, -1) : String(fresh)));
    for (const header of headers) header.value = header.value.replace(pattern, () => String(fresh));
  }
  const sent = new Map<string, Header>();
  for (const header of headers) {
    if (SKIPPED_HEADERS.test(header.name)) continue;
    if (header.value === REDACTED) { notes.push(`${header.name} was hidden when recorded; add it under Header overrides.`); continue; }
    sent.set(header.name.toLowerCase(), header);
  }
  for (const header of options.headers) if (header.name.trim()) sent.set(header.name.trim().toLowerCase(), { name: header.name.trim(), value: header.value });
  if (body.includes(REDACTED)) notes.push("The body has values that were hidden when recorded. Edit them before running.");
  return { url: retarget(url, options.targetOrigin), body, headers: [...sent.values()], notes };
}

/** Runs the enabled steps in order, one after another, handing each response to the steps that depend on it. */
export async function run(steps: Step[], options: RunOptions, onResult: (id: string, result: StepResult | "running") => void, signal: AbortSignal) {
  const { fetch } = await import("@tauri-apps/plugin-http");
  const responses = new Map<string, unknown>();
  for (const step of steps) {
    if (!step.enabled) continue;
    if (signal.aborted) return;
    onResult(step.id, "running");
    const { url, body, headers, notes } = prepare(step, options, responses);
    const started = performance.now();
    try {
      const hasBody = !["GET", "HEAD"].includes(step.method) && body !== "";
      const reply = await fetch(url, {
        method: step.method, signal, redirect: "manual",
        headers: Object.fromEntries(headers.map((header) => [header.name, header.value])),
        body: hasBody ? body : undefined,
      });
      const text = await reply.text();
      try { responses.set(step.id, JSON.parse(text)); } catch { /* not JSON, nothing for later steps to read */ }
      onResult(step.id, { status: reply.status, ms: Math.round(performance.now() - started), body: text.slice(0, 200_000), notes });
    } catch (error) {
      if (signal.aborted) return;
      onResult(step.id, { error: error instanceof Error ? error.message : String(error), ms: Math.round(performance.now() - started), notes });
    }
  }
}
