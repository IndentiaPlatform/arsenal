import { http, HttpResponse } from "msw";
import { afterEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { access, ApiError, artifactory, buildUrl, encodePath, errorMessage } from "./index";

describe("http helpers", () => {
  it("builds query strings and skips empty values", () => {
    expect(buildUrl("/x", { a: 1, b: undefined, c: "", d: "z" })).toBe("/x?a=1&d=z");
    expect(buildUrl("/x")).toBe("/x");
  });
  it("encodes path segments", () => {
    expect(encodePath("/a b/c#d/")).toBe("a%20b/c%23d");
  });
  it("tells a call the backend does not route from a missing resource (C1)", () => {
    expect(new ApiError(501, "x", { errors: [{ status: 501, message: "Not implemented" }] }).notServed).toBe(true);
    expect(new ApiError(405, "x", "").notServed).toBe(true);
    expect(new ApiError(404, "x", "").notServed).toBe(true);
    expect(new ApiError(404, "x", { errors: [{ status: 404, message: "Repository 'a' not found" }] }).notServed).toBe(false);
    expect(new ApiError(400, "x", "").notServed).toBe(false);
    expect(errorMessage(405, "")).toBe("This server does not offer this function (HTTP 405)");
    expect(errorMessage(404, "")).toBe("This server does not offer this function (HTTP 404)");
  });
  it("reads the errors envelope", () => {
    expect(errorMessage(400, { errors: [{ status: 400, message: "bad key" }] })).toBe("bad key");
    expect(errorMessage(500, "")).toBe("HTTP 500");
  });
});

describe("artifactory client", () => {
  it("lists repositories with filters and pagination headers", async () => {
    let seen = "";
    server.use(
      http.get("*/artifactory/api/repositories", ({ request }) => {
        seen = new URL(request.url).search;
        return HttpResponse.json([{ key: "a", type: "LOCAL", packageType: "Generic" }], {
          headers: { "X-Total-Count": "7", "X-Result-Offset": "0", "X-Result-Limit": "1" },
        });
      }),
    );
    const page = await artifactory.listRepositories({ type: "local", limit: 1, offset: 0 });
    expect(seen).toBe("?type=local&limit=1&offset=0");
    expect(page).toEqual({ items: [{ key: "a", type: "LOCAL", packageType: "Generic" }], total: 7, offset: 0, limit: 1 });
  });

  it("sends the CSRF header and cookies", async () => {
    let xrw: string | null = null;
    server.use(
      http.get("*/artifactory/api/system/ping", ({ request }) => {
        xrw = request.headers.get("x-requested-with");
        return HttpResponse.text("OK");
      }),
    );
    expect(await artifactory.ping()).toBe("OK");
    expect(xrw).toBe("XMLHttpRequest");
  });

  it("turns error envelopes into ApiError", async () => {
    const e = await artifactory.storage("libs-release-local", "missing").catch((x) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect(e.status).toBe(404);
    expect(e.message).toBe("Unable to find item");
  });
});

describe("access client", () => {
  it("lists and revokes tokens", async () => {
    expect((await access.listTokens()).map((t) => t.token_id)).toContain("tok-1");
    await access.revokeToken("tok-1");
    expect((await access.listTokens()).map((t) => t.token_id)).not.toContain("tok-1");
  });
});

describe("VITE_API_BASE", () => {
  afterEach(() => vi.unstubAllEnvs());

  it("prefixes root-relative API paths only", () => {
    vi.stubEnv("VITE_API_BASE", "/arsenal/");
    expect(buildUrl("/artifactory/api/repositories")).toBe("/arsenal/artifactory/api/repositories");
    expect(buildUrl("/api/v1/auth/me", { a: 1 })).toBe("/arsenal/api/v1/auth/me?a=1");
    expect(buildUrl("https://other.example/x")).toBe("https://other.example/x");
  });

  it("leaves paths alone when unset", () => {
    vi.stubEnv("VITE_API_BASE", "");
    expect(buildUrl("/artifactory/api/repositories")).toBe("/artifactory/api/repositories");
  });
});
