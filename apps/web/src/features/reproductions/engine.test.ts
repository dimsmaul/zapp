import { expect, test } from "bun:test";
import type { Step } from "./api";
import { bindingsFor, prepare, retarget } from "./engine";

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

test("short values are not treated as shared", () => {
  expect(bindingsFor(step({ url: "https://x.test/a/12" }), [{ id: "a", response: { id: 12 } }])).toEqual([]);
  expect(retarget("https://a.test/p?q=1", "http://localhost:3000/")).toBe("http://localhost:3000/p?q=1");
});
