import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { request } from "../api/http";
import { server } from "../mocks/server";
import { resetMockState } from "../mocks/handlers";
import { loginPath, safeNext } from "./next";
import {
  REFRESH_LEAD_MS,
  clearSession,
  expiresAt,
  onSessionExpired,
  recordTokens,
  refreshDelay,
  maySignedIn,
  refreshSession,
} from "./session";

describe("safeNext", () => {
  it.each([
    [null, "/"],
    ["", "/"],
    ["/repositories?type=local", "/repositories?type=local"],
    ["//evil.example/x", "/"],
    ["/\\evil.example", "/"],
    ["https://evil.example", "/"],
    ["/login?next=/x", "/"],
    ["/logout", "/"],
  ])("%s -> %s", (raw, want) => expect(safeNext(raw)).toBe(want));

  it("builds the login path with an encoded next", () => {
    expect(loginPath("/")).toBe("/login");
    expect(loginPath("/repositories?type=remote")).toBe("/login?next=%2Frepositories%3Ftype%3Dremote");
  });
});

describe("session expiry", () => {
  it("schedules the refresh one lead interval before expiry", () => {
    const now = 1_000_000;
    recordTokens(1800, now);
    expect(expiresAt()).toBe(now + 1_800_000);
    expect(refreshDelay(now)).toBe(1_800_000 - REFRESH_LEAD_MS);
    expect(refreshDelay(now + 1_799_000)).toBe(5_000);
    clearSession();
    expect(refreshDelay(now)).toBeNull();
  });

  it("forgets the expiry when the answer has none", () => {
    recordTokens(1800);
    recordTokens(undefined);
    expect(expiresAt()).toBeNull();
  });
});

describe("silent refresh on 401", () => {
  it("refreshes once and retries the request", async () => {
    resetMockState(true, true);
    let calls = 0;
    server.use(
      http.get("*/artifactory/api/probe", () =>
        ++calls === 1 ? HttpResponse.json({}, { status: 401 }) : HttpResponse.json({ ok: true }),
      ),
    );
    await expect(request("/artifactory/api/probe")).resolves.toEqual({ ok: true });
    expect(calls).toBe(2);
    expect(expiresAt()).not.toBeNull();
  });

  it("shares one refresh between concurrent callers", async () => {
    resetMockState(true, true);
    let refreshes = 0;
    server.use(
      http.post("*/api/v1/auth/refresh", () => {
        refreshes++;
        return HttpResponse.json({ expires_in: 60 });
      }),
    );
    await Promise.all([refreshSession(), refreshSession(), refreshSession()]);
    expect(refreshes).toBe(1);
  });

  it("reports an expired session when the refresh fails", async () => {
    resetMockState(false, false);
    const expired = vi.fn();
    const off = onSessionExpired(expired);
    server.use(http.get("*/artifactory/api/probe", () => HttpResponse.json({}, { status: 401 })));
    await expect(request("/artifactory/api/probe")).rejects.toMatchObject({ status: 401 });
    expect(expired).toHaveBeenCalledTimes(1);
    off();
  });

  it("skips the refresh call without the session hint, and drops the hint when the refresh fails", async () => {
    resetMockState(false, false);
    let refreshes = 0;
    server.use(
      http.post("*/api/v1/auth/refresh", () => {
        refreshes++;
        return HttpResponse.json({}, { status: 401 });
      }),
    );
    expect(maySignedIn()).toBe(true);
    await expect(refreshSession()).resolves.toBe(false);
    expect(refreshes).toBe(1);
    expect(maySignedIn()).toBe(false);
    await expect(refreshSession()).resolves.toBe(false);
    expect(refreshes).toBe(1);
  });

  it("does not refresh for the auth endpoints themselves", async () => {
    resetMockState(false, true);
    let refreshes = 0;
    server.use(
      http.post("*/api/v1/auth/refresh", () => {
        refreshes++;
        return HttpResponse.json({ expires_in: 60 });
      }),
    );
    await expect(request("/api/v1/auth/login", { method: "POST", body: {}, noAuthRetry: true })).rejects.toMatchObject({
      status: 401,
    });
    expect(refreshes).toBe(0);
  });
});
