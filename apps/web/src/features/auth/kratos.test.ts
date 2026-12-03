import { expect, test } from "bun:test";
import { browserFlowUrl, nextStep, submitBody } from "./kratos";

const kratos = "https://sso.test";
const web = "https://zapp.test";

test("a new flow starts at Kratos and comes back through the session exchange", () => {
  expect(browserFlowUrl(kratos, "login", web, "/login?ref=extension&state=a")).toBe(
    "https://sso.test/self-service/login/browser?return_to=" + encodeURIComponent("https://zapp.test/auth/session?return=" + encodeURIComponent("/login?ref=extension&state=a")),
  );
  // A return path to another site is dropped.
  expect(browserFlowUrl(kratos, "registration", web, "//evil.test")).toContain(encodeURIComponent("/auth/session?return=%2F"));
  // Settings comes back to Zapp's settings page.
  expect(browserFlowUrl(kratos, "settings", web, "/")).toBe(`https://sso.test/self-service/settings/browser?return_to=${encodeURIComponent("https://zapp.test/settings")}`);
});

test("the form is sent as JSON with the button that was pressed", () => {
  const form = [["csrf_token", "t"], ["identifier", "ana@acme.test"], ["password", "secret"]] as [string, string][];
  expect(submitBody(form, { name: "method", value: "password" })).toEqual({ csrf_token: "t", identifier: "ana@acme.test", password: "secret", method: "password" });
  expect(submitBody(form, null)).toEqual({ csrf_token: "t", identifier: "ana@acme.test", password: "secret" });
});

test("what to do after Kratos answers", () => {
  const flow = { id: "f1", ui: { action: "", method: "POST", nodes: [] } };
  expect(nextStep("login", 200, { session: {} }, "/auth/session")).toEqual({ go: "/auth/session" });
  expect(nextStep("registration", 200, { continue_with: [{ action: "show_verification_ui", flow: { id: "v1" } }] }, "/auth/session?return=%2F"))
    .toEqual({ go: "/auth/verification?flow=v1&return=%2F" });
  expect(nextStep("registration", 200, { session: {} }, "/auth/session")).toEqual({ go: "/auth/session" });
  expect(nextStep("settings", 200, flow, "/x")).toEqual({ flow });
  expect(nextStep("login", 400, flow, "/x")).toEqual({ flow });
  expect(nextStep("recovery", 422, { redirect_browser_to: "https://zapp.test/auth/settings?flow=s1" }, "/x")).toEqual({ go: "https://zapp.test/auth/settings?flow=s1" });
  expect(nextStep("login", 410, {}, "/x")).toEqual({ restart: true });
  expect(nextStep("login", 403, {}, "/x")).toEqual({ restart: true });
  expect(nextStep("login", 500, {}, "/x")).toEqual({ error: "Sign-in is unavailable. Try again in a moment." });
  // Already signed in at Kratos (an old or second-tab form): no flow to show, so go on to Zapp.
  expect(nextStep("login", 400, { error: { id: "session_already_available" } }, "/auth/session")).toEqual({ go: "/auth/session" });
});
