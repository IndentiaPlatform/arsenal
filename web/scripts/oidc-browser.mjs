/* global document */
// Exercise a production build, redirects and cookies without contacting an
// identity service. Playwright handles every request, including the test IdP.
import { chromium, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { strict as assert } from "node:assert";
const build = resolve(process.argv[2] ?? "dist");
const prefix = process.argv[3] ?? "";
const stack = process.argv[4] === "stack";
const origin = "https://registry.example.test";
const home = origin + prefix;
const browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
try {
  for (const name of ["Keycloak", "ZITADEL"]) {
    const page = await browser.newPage({ locale: "en-US", serviceWorkers: "block" });
    const errors = [];
    let exchanges = 0,
      gates = 0;
    const provider = "https://issuer.example.test" + (name === "Keycloak" ? "/realms/dev" : "");
    const code = crypto.randomUUID();
    page.on("pageerror", (err) => errors.push(err.message));
    page.setDefaultTimeout(7500);
    await page.route("**/*", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const json = (data, status = 200) => route.fulfill({ status, json: data });
      // Use top-level navigations so each hop is intercepted without DNS or a live server.
      const redirect = (location) =>
        route.fulfill({
          contentType: "text/html",
          body: "<script>location.replace(" + JSON.stringify(location) + ")</script>",
        });
      const session = (await request.headerValue("cookie"))?.includes("ak_access_token=session-test");
      if (url.href === provider + "/authorize")
        return redirect(home + "/api/v1/auth/sso/oidc/callback?code=idp-code&state=state");
      if (url.origin !== origin || !url.pathname.startsWith(prefix + "/")) {
        errors.push("Unexpected request outside deployment");
        return route.abort();
      }
      const path = url.pathname.slice(prefix.length);
      if (/^\/assets\/[\w.-]+\.(css|js|svg)$/.test(path)) return route.fulfill({ path: build + path });
      if (path === "/api/v1/auth/me") return session ? json({ username: "test", is_admin: true }) : json({}, 401);
      if (path === "/api/v1/auth/refresh") return json({}, 401);
      if (path === "/api/v1/auth/sso/gate") {
        gates++;
        return json({}, 404);
      }
      if (path === "/api/v1/auth/sso/providers")
        return json([{ id: "one", name, provider_type: "oidc", login_url: "https://ignored.invalid/login" }]);
      if (path === "/api/v1/auth/sso/oidc/one/login") return redirect(provider + "/authorize");
      if (path === "/api/v1/auth/sso/oidc/callback") return redirect(home + "/callback?code=" + code);
      if (path === "/api/v1/auth/sso/exchange") {
        exchanges++;
        if (
          request.method() !== "POST" ||
          request.postDataJSON().code !== code ||
          request.headers()["x-requested-with"] !== "XMLHttpRequest"
        )
          return json({}, 403);
        return route.fulfill({
          status: 200,
          json: { expires_in: 900 },
          headers: { "set-cookie": "ak_access_token=session-test; Path=/; HttpOnly; Secure; SameSite=Lax" },
        });
      }
      if (path === "/api/v1/admin/sso/oidc") return session ? json([]) : json({}, 403);
      if (path === "/access/api/v1/projects") return json([]);
      if (path === "/artifactory/api/system/ping") return route.fulfill({ body: "OK" });
      if (request.isNavigationRequest())
        return route.fulfill({ contentType: "text/html", body: readFileSync(build + "/index.html") });
      errors.push("Unexpected resource " + path);
      return route.abort();
    });
    const target = home + "/admin/oidc?project=alpha";
    await page.goto(target);
    await page.getByRole("button", { name: "Sign in with " + name, exact: true }).click();
    await expect(page.getByText("No providers configured")).toBeVisible();
    assert.equal(page.url(), target);
    assert.equal(exchanges, 1);
    assert.equal(gates, stack ? 1 : 0);
    assert.deepEqual(errors, []);
    assert.equal(
      await page
        .evaluate(() => [document.cookie, JSON.stringify(sessionStorage), JSON.stringify(localStorage)].join(" "))
        .then((s) => s.includes(code) || s.includes("session-test")),
      false,
    );
    assert.equal(await page.evaluate(() => document.getAnimations().length), 0);
    console.log(
      "OK",
      name,
      stack ? "gateway fallback" : "standalone",
      prefix || "/",
      "one exchange, HTTP-only session and project restored",
    );
    await page.close();
  }
} finally {
  await browser.close();
}
