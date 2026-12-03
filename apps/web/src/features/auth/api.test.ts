import { expect, test } from "bun:test";
import { safeReturn, ssoStartUrl } from "./api";

test("SSO return paths stay on this site", () => {
  expect(safeReturn("/login?ref=extension&state=a")).toBe("/login?ref=extension&state=a");
  for (const path of [undefined, 7, "", "login", "//evil.test", "/\\evil.test", "https://evil.test", "/a\r\nb"]) {
    expect(safeReturn(path)).toBe("/");
  }
});

test("the SSO button carries the return path to the server", () => {
  expect(ssoStartUrl("/login?ref=extension&state=a")).toBe("/api/v1/auth/sso/start?return=%2Flogin%3Fref%3Dextension%26state%3Da");
  expect(ssoStartUrl("//evil.test")).toBe("/api/v1/auth/sso/start?return=%2F");
});
