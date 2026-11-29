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

test("hidden headers are not sent unless overridden", () => {
  const next = step({ headers: [{ name: "Authorization", value: "[REDACTED]" }, { name: "Accept", value: "*/*" }, { name: "Host", value: "x" }] });
  expect(prepare(next, { targetOrigin: "", headers: [] }, new Map()).headers.map((header) => header.name)).toEqual(["Accept"]);
  const overridden = prepare(next, { targetOrigin: "", headers: [{ name: "authorization", value: "Bearer abc" }] }, new Map());
  expect(overridden.headers.find((header) => header.name.toLowerCase() === "authorization")?.value).toBe("Bearer abc");
});

test("the web app's own requests are skipped, the backend is kept, other sites are off by default", () => {
  const page = "https://app.acme.com/orders";
  expect(relation("https://app.acme.com/assets/data.json", page)).toBe("skip");
  expect(relation("https://app.acme.com/locales/en.js", page)).toBe("skip");
  expect(relation("https://app.acme.com/api/orders", page)).toBe("own");
  expect(relation("https://api.acme.com/orders", page)).toBe("own");
  expect(relation("http://localhost:8080/orders", "http://localhost:5173/")).toBe("own");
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

test("short values are not treated as shared", () => {
  expect(bindingsFor(step({ url: "https://x.test/a/12" }), [{ id: "a", response: { id: 12 } }])).toEqual([]);
  expect(retarget("https://a.test/p?q=1", "http://localhost:3000/")).toBe("http://localhost:3000/p?q=1");
});
