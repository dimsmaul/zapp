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
// The HTTP plugin drops these unless its unsafe-headers feature is on, so say so instead of failing silently.
const UNSENDABLE_HEADERS = /^(cookie|origin|referer)$/i;
const MAX_KEPT_RESPONSE = 1024 * 1024;

type Part = Record<string, unknown> | undefined;
type Path = (string | number)[];

// ---- Building a reproduction from a recording ----

const STATIC_FILE = /\.(js|mjs|css|map|html?|png|jpe?g|gif|webp|avif|svg|ico|woff2?|ttf|otf|mp4|webm|wasm)$/i;
const API_PATH = /(^|\/)(api|graphql|trpc|rpc|v\d+)(\/|$)/i;

/**
 * Tells a backend call from the rest of what the page fetched:
 * "skip" = the web app itself (its own files and pages), "own" = an API call on the page's own origin,
 * "other" = any other origin, kept but off by default. That includes a backend on a sibling subdomain
 * (api.acme.com for app.acme.com): telling it apart from a stranger on a shared host (a.vercel.app and
 * b.vercel.app) needs the public suffix list, so the person turns such calls on instead.
 */
export function relation(url: string, pageUrl: string | undefined): "skip" | "own" | "other" {
  let target: URL;
  try { target = new URL(url); } catch { return "skip"; }
  if (!/^https?:$/.test(target.protocol) || STATIC_FILE.test(target.pathname)) return "skip";
  let page: URL;
  try { page = new URL(pageUrl ?? ""); } catch { return "other"; }
  if (target.origin === page.origin) return API_PATH.test(target.pathname) ? "own" : "skip";
  // The same host on another port (a dev server on :5173 calling its API on :8080) is still the app's own backend.
  return target.hostname === page.hostname ? "own" : "other";
}

function originOf(url: string | undefined) {
  try { return new URL(url ?? "").origin; } catch { return undefined; }
}

function isCall(event: TimelineEvent, pageUrl: string | undefined) {
  const type = String(event.data?.resourceType ?? "").toLowerCase();
  return event.category === "network" && (type === "xhr" || type === "fetch") && relation(String(event.data?.url ?? ""), pageUrl) !== "skip";
}

async function callsBetween(reportId: string, access: ReportAccess, from: number, to: number, pageUrl: string | undefined, signal: AbortSignal) {
  const calls: TimelineEvent[] = [];
  let cursor: string | null = null;
  do {
    const page = await listEvents(reportId, "network", access, cursor, signal);
    for (const event of page.items) if (event.offsetMs >= from && event.offsetMs < to && isCall(event, pageUrl)) calls.push(event);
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
export async function buildSteps(reportId: string, access: ReportAccess, startMs: number, nextActionMs: number | null, pageUrl: string | undefined, signal: AbortSignal) {
  const end = Math.min(nextActionMs ?? Infinity, startMs + WINDOW_MS);
  const calls = await callsBetween(reportId, access, startMs, end, pageUrl, signal);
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
      enabled: relation(String(calls[index].data?.url ?? ""), pageUrl) === "own",
      offsetMs: calls[index].offsetMs,
      durationMs: typeof calls[index].data?.durationMs === "number" ? Math.round(calls[index].data.durationMs as number) : null,
      method: String(request?.method ?? calls[index].data?.method ?? "GET").toUpperCase(),
      url: String(request?.url ?? calls[index].data?.url ?? ""),
      headers: Array.isArray(request?.headers) ? (request.headers as Header[]) : [],
      body: text,
      ...(note ? { bodyNote: note } : {}),
      status,
      bindings: [],
      ...(originOf(pageUrl) ? { pageOrigin: originOf(pageUrl) } : {}),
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

/** The target as an origin, or an error when it is set but is not an http(s) URL. */
export function parseTarget(targetOrigin: string) {
  if (!targetOrigin.trim()) return "";
  let target: URL;
  try { target = new URL(targetOrigin.trim()); } catch { throw new Error(`The target "${targetOrigin}" is not a valid URL.`); }
  if (!/^https?:$/.test(target.protocol)) throw new Error("The target must start with http:// or https://.");
  return target.origin;
}

/**
 * Sends the request to `targetOrigin` instead of where it was recorded, when one is set. Throws when the target is
 * not a valid URL, rather than quietly sending the request to where it was recorded (often production).
 */
export function retarget(url: string, targetOrigin: string) {
  const target = parseTarget(targetOrigin);
  if (!target) return url;
  const original = new URL(url);
  return `${target}${original.pathname}${original.search}${original.hash}`;
}

/** retarget for display while the target is being typed: shows the recorded URL until the target parses. */
export function previewUrl(url: string, targetOrigin: string) {
  try { return retarget(url, targetOrigin); } catch { return url; }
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
    if (UNSENDABLE_HEADERS.test(header.name)) { notes.push(`${header.name} cannot be sent by the desktop app; a server that checks it may answer 401 or 403.`); continue; }
    if (header.value === REDACTED) { notes.push(`${header.name} was hidden when recorded; add it under Header overrides.`); continue; }
    sent.set(header.name.toLowerCase(), header);
  }
  const finalUrl = retarget(url, options.targetOrigin);
  // Overrides usually carry credentials, so they only go to the target, or to the recorded page's own origin.
  // A call to any other host goes out without them.
  const trusted = [parseTarget(options.targetOrigin), step.pageOrigin].filter(Boolean);
  const overrides = options.headers.filter((header) => header.name.trim() && !UNSENDABLE_HEADERS.test(header.name.trim()));
  if (trusted.includes(originOf(finalUrl))) {
    for (const header of overrides) sent.set(header.name.trim().toLowerCase(), { name: header.name.trim(), value: header.value });
  } else if (overrides.length) {
    notes.push(`Header overrides were not sent to ${originOf(finalUrl) ?? finalUrl}: they only go to the target or the recorded page's origin.`);
  }
  if (body.includes(REDACTED)) notes.push("The body has values that were hidden when recorded. Edit them before running.");
  return { url: finalUrl, body, headers: [...sent.values()], notes };
}

/**
 * Works out when each enabled step starts, the way the recording did it.
 * A step that began after another had finished waits for that one (a sequence) and then for the idle gap that was recorded;
 * steps that overlapped in the recording have nothing to wait for and start together (parallel).
 */
export function plan(steps: Step[]) {
  const on = steps.filter((step) => step.enabled).sort((a, b) => a.offsetMs - b.offsetMs);
  const end = (step: Step) => step.offsetMs + (step.durationMs ?? 0);
  return on.map((step) => {
    const before = on.filter((other) => other.offsetMs < step.offsetMs && end(other) <= step.offsetMs);
    const delayMs = before.length ? step.offsetMs - Math.max(...before.map(end)) : step.offsetMs - on[0].offsetMs;
    return { step, after: before.map((other) => other.id), delayMs };
  });
}

function sleep(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const timer = setTimeout(resolve, ms);
    signal.addEventListener("abort", () => { clearTimeout(timer); reject(signal.reason); }, { once: true });
  });
}

/** Replays the enabled steps on the recording's timeline: sequences wait, with their recorded gaps; overlapping calls run in parallel. */
export async function run(steps: Step[], options: RunOptions, onResult: (id: string, result: StepResult | "running") => void, signal: AbortSignal) {
  parseTarget(options.targetOrigin); // a bad target stops the run before any request goes out
  const { fetch } = await import("@tauri-apps/plugin-http");
  const responses = new Map<string, unknown>();
  const sources = new Set(steps.flatMap((step) => step.bindings.map((binding) => binding.from)));
  const finished = new Map<string, Promise<void>>();
  for (const { step, after, delayMs } of plan(steps)) {
    finished.set(step.id, (async () => {
      try {
        await Promise.all(after.map((id) => finished.get(id)));
        await sleep(delayMs, signal);
      } catch {
        return; // stopped
      }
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
        // Keep a parsed response only if a later step takes a value from it, and only up to 1 MB.
        if (sources.has(step.id)) {
          if (text.length > MAX_KEPT_RESPONSE) notes.push("The response was too large to take values from; later steps keep their recorded values.");
          else try { responses.set(step.id, JSON.parse(text)); } catch { /* not JSON, nothing for later steps to read */ }
        }
        onResult(step.id, { status: reply.status, ms: Math.round(performance.now() - started), body: text.slice(0, 200_000), notes });
      } catch (error) {
        if (signal.aborted) return;
        onResult(step.id, { error: error instanceof Error ? error.message : String(error), ms: Math.round(performance.now() - started), notes });
      }
    })());
  }
  await Promise.all(finished.values());
}
