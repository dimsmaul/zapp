import { expect, test } from "bun:test";
import type { Step } from "./api";
import { bindingsFor, plan, prepare, relation, retarget } from "./engine";

const step = (patch: Partial<Step>): Step => ({
  id: "b", enabled: true, offsetMs: 0, method: "GET", url: "https://api.example.com/orders/ord_12345", headers: [], body: "", status: 200, bindings: [], ...patch,
});

test("a value an earlier response returned is found in the next request and replaced on replay", () => {
  const create = { id: "a", response: { data: { id: "ord_12345", count: 3 } } };
  const next = step({ url: "https://api.example.com/orders/ord_12345", body: '{"order":"ord_12345","qty":3}' });
  const bindings = bindingsFor(next, [create]);
  expect(bindings).toEqual([{ from: "a", path: ["data", "id"], original: "ord_12345" }]);

  const replay = prepare({ ...next, bindings }, { targetOrigin: "http://localhost:8080", headers: [] }, new Map([["a", { data: { id: "ord_99999" } }]]));
  expect(replay.url).toBe("http://localhost:8080/orders/ord_99999");
  expect(replay.body).toBe('{"order":"ord_99999","qty":3}');
});

const authorization = (prepared: ReturnType<typeof prepare>) =>
  prepared.headers.find((header) => header.name.toLowerCase() === "authorization")?.value;
const override = [{ name: "authorization", value: "Bearer abc" }];

test("hidden headers are not sent unless overridden", () => {
  const next = step({ pageOrigin: "https://api.example.com", headers: [{ name: "Authorization", value: "[REDACTED]" }, { name: "Accept", value: "*/*" }, { name: "Host", value: "x" }] });
  expect(prepare(next, { targetOrigin: "", headers: [] }, new Map()).headers.map((header) => header.name)).toEqual(["Accept"]);
  expect(authorization(prepare(next, { targetOrigin: "", headers: override }, new Map()))).toBe("Bearer abc");
});

test("header overrides only go to the target or the recorded page's origin", () => {
  const elsewhere = step({ url: "http://169.254.169.254/latest/meta-data", pageOrigin: "https://app.acme.com" });
  const skipped = prepare(elsewhere, { targetOrigin: "", headers: override }, new Map());
  expect(authorization(skipped)).toBeUndefined();
  expect(skipped.notes.join(" ")).toContain("not sent to http://169.254.169.254");
  // Retargeted to the target, so the override goes with it.
  expect(authorization(prepare(elsewhere, { targetOrigin: "http://localhost:8080", headers: override }, new Map()))).toBe("Bearer abc");
  // A reproduction saved before pageOrigin existed only sends overrides to a target.
  expect(authorization(prepare(step({}), { targetOrigin: "", headers: override }, new Map()))).toBeUndefined();
});

test("a target that is not a URL stops the replay instead of sending it to the recorded host", () => {
  expect(() => retarget("https://prod.acme.com/api/orders", "http://")).toThrow("not a valid URL");
  expect(() => retarget("https://prod.acme.com/api/orders", "localhost:8080")).toThrow("http:// or https://");
  expect(() => retarget("https://prod.acme.com/api/orders", "ftp://files.acme.com")).toThrow("http:// or https://");
  expect(() => prepare(step({}), { targetOrigin: "nope", headers: [] }, new Map())).toThrow();
});

test("the web app's own requests are skipped, the backend is kept, other sites are off by default", () => {
  const page = "https://app.acme.com/orders";
  expect(relation("https://app.acme.com/assets/data.json", page)).toBe("skip");
  expect(relation("https://app.acme.com/locales/en.js", page)).toBe("skip");
  expect(relation("https://app.acme.com/api/orders", page)).toBe("own");
  expect(relation("http://localhost:8080/orders", "http://localhost:5173/")).toBe("own");
  // Sibling subdomains and shared hosting suffixes are someone else until the person turns them on.
  expect(relation("https://api.acme.com/orders", page)).toBe("other");
  expect(relation("https://attacker.vercel.app/api/x", "https://mine.vercel.app/")).toBe("other");
  expect(relation("https://a.co.uk/api/x", "https://b.co.uk/")).toBe("other");
  expect(relation("https://o1.ingest.sentry.io/api/1/envelope", page)).toBe("other");
});

test("the replay keeps the recorded timeline: overlap runs in parallel, a sequence waits and keeps its gap", () => {
  // a: 0-100ms. b and c start together at 20ms (parallel with a). d starts 5s after a and b finished.
  const calls = [
    step({ id: "a", offsetMs: 1000, durationMs: 100 }),
    step({ id: "b", offsetMs: 1020, durationMs: 200 }),
    step({ id: "c", offsetMs: 1020, durationMs: 50 }),
    step({ id: "d", offsetMs: 6220, durationMs: 10 }),
    step({ id: "off", offsetMs: 1500, enabled: false }),
  ];
  const planned = Object.fromEntries(plan(calls).map(({ step: { id }, after, delayMs }) => [id, { after, delayMs }]));
  expect(planned.a).toEqual({ after: [], delayMs: 0 });
  expect(planned.b).toEqual({ after: [], delayMs: 20 });
  expect(planned.c).toEqual({ after: [], delayMs: 20 });
  expect(planned.d.after.sort()).toEqual(["a", "b", "c"]);
  expect(planned.d.delayMs).toBe(5000);
  expect(planned.off).toBeUndefined();
});

test("headers the desktop app cannot send are left out with a note", () => {
  const next = step({ pageOrigin: "https://api.example.com", headers: [{ name: "Cookie", value: "a=1" }, { name: "Accept", value: "*/*" }] });
  const prepared = prepare(next, { targetOrigin: "", headers: [{ name: "Origin", value: "https://x.test" }] }, new Map());
  expect(prepared.headers.map((header) => header.name)).toEqual(["Accept"]);
  expect(prepared.notes.join(" ")).toContain("Cookie cannot be sent");
});

test("short values are not treated as shared", () => {
  expect(bindingsFor(step({ url: "https://x.test/a/12" }), [{ id: "a", response: { id: 12 } }])).toEqual([]);
  expect(retarget("https://a.test/p?q=1", "http://localhost:3000/")).toBe("http://localhost:3000/p?q=1");
});
