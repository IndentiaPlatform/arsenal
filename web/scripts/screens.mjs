/* global document, requestAnimationFrame, window */
// Check the whole React route table, including hidden compatibility routes.
// Only loopback fixtures. No production session or writes.
import { stripVTControlCharacters } from "node:util";
import { readFileSync, writeFileSync } from "node:fs";
import { chromium, expect } from "@playwright/test";
import { matchPath } from "react-router";
import assert from "node:assert/strict";
const native = process.argv.includes("--native");
const host = new URL(process.env.SCREEN_URL || (native ? "https://127.0.0.1:15248" : "http://127.0.0.1:15173"));
assert.equal(host.hostname, "127.0.0.1");
const code = readFileSync("src/app/router.tsx", "utf8").split("export const routes:")[1];
const patterns = [
  "/",
  ...Array.from(code.matchAll(/(?:path:\s*|\[\s*(?="admin\/))"([^"]+)"/g), (m) => "/" + m[1].replace(/^\//, "")),
];
if (native) patterns.push("/admin/supply-chain", "/admin/jobs", "/models");
const cases = {
  "/artifacts/*": [
    "/artifacts",
    "/artifacts/libs-release-local/",
    "/artifacts/libs-release-local/com/example-1.0.jar",
    "/artifacts/auto-trashcan/",
    "/artifacts/docker-local/app/1.0/manifest.json",
    "/artifacts/pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl",
  ],
  "/repositories/*": ["/repositories/libs-release-local/"],
  "/packages/:type/:name": ["/packages/maven/org.acme%3Ademo"],
  "/packages/:type/:name/:version": ["/packages/maven/org.acme%3Ademo/1.2.0"],
  "/docs/*": ["/docs"],
  "/models/:ns/:name": ["/models/acme/tiny-llama"],
  "/datasets/:ns/:name": ["/datasets/acme/dutch-reviews"],
  "/collections/:owner/:slug": ["/collections/acme/nederlandse-llms"],
  "/builds/:name": ["/builds/arsenal-backend?project=alpha"],
  "/builds/:name/:number": ["/builds/arsenal-backend/42?project=alpha"],
  "/release-bundles/:name": ["/release-bundles/arsenal-release?project=alpha"],
  "/release-bundles/:name/:version": ["/release-bundles/arsenal-release/1.2.0?project=alpha"],
  "/release-lifecycle/*": ["/release-lifecycle"],
  "/admin/repositories/new/:class": ["local", "remote", "virtual", "federated"].map(
    (c) => "/admin/repositories/new/" + c,
  ),
  "/admin/repositories/:class/:key/edit": [
    "local/libs-release-local",
    "remote/npm-remote",
    "virtual/libs-virtual",
    "federated/libs-federated",
  ].map((c) => "/admin/repositories/" + c + "/edit"),
  "/admin/monitoring/federation/:key/connections": ["/admin/monitoring/federation/libs-federated/connections"],
  "/admin/settings/property-sets/:name": ["/admin/settings/property-sets/release"],
  "/admin/permissions/:name": ["/admin/permissions/release-admins"],
  "/admin/cleanup/new/:kind": ["packages", "bundles", "builds"].map((s) => "/admin/cleanup/new/" + s),
  "/admin/cleanup/:kind/:key": ["/admin/cleanup/packages/old-snapshots", "/admin/cleanup/builds/ci-builds"],
  "/admin/webhooks/:key": ["/admin/webhooks/deploy-notify"],
  "/admin/scanning/*": [
    "",
    "/scans",
    "/policies",
    "/watches",
    "/violations",
    "/exceptions",
    "/sbom",
    "/reports",
    "/curation",
  ].map((s) => "/admin/scanning" + s),
  "/search": ["/search", "/search?type=artifacts&q=example"],
  "/callback": ["/callback?error=access_denied"],
  "/auth/callback": ["/auth/callback?error=access_denied"],
  "/*": ["/no-such-page"],
};
const routes = patterns.flatMap((pattern) =>
  (cases[pattern] ?? [pattern.replace(":key", "alpha")]).map((url) => {
    assert(!/[:*]/.test(url) && matchPath(pattern, url.split("?")[0]), "Add example for " + pattern);
    return { pattern, url };
  }),
);
const redirects = {
  "/repositories/libs-release-local/": "/artifacts/libs-release-local/",
  "/release-lifecycle": "/release-bundles",
  "/admin/monitoring": "/admin/monitoring/federation",
  "/admin/import-export": "/admin/import-export/repositories",
  "/admin/identity": "/admin/users",
  "/tokens": "/admin/tokens",
};
const browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
const results = [];
async function run(width, locale) {
  const p = await browser.newPage({ ignoreHTTPSErrors: native, viewport: { width, height: 885 }, locale });
  p.setDefaultTimeout(5800);
  let errors = [];
  p.on("pageerror", (e) => errors.push(e.message.slice(0, 125)));
  p.on("console", (e) => {
    if (e.type() === "error" && !/Failed to load resource/.test(e.text())) errors.push(e.text().slice(0, 120));
  });
  p.on("response", (r) => {
    const u = new URL(r.url());
    // These compatibility APIs represent absence as 404. Restrict exceptions
    // to the documented operation and still fail on a rendered error.
    if (
      !native &&
      r.status() === 404 &&
      (/^\/artifactory\/api\/(replications\/[^/]+|search\/buildArtifacts)$/.test(u.pathname) ||
        /^\/access\/api\/v1\/projects\/_\/repositories\/[^/]+$/.test(u.pathname) ||
        /^\/lifecycle\/api\/v2\/release_bundle\/export\/[^/]+\/[^/]+\/status$/.test(u.pathname) ||
        (u.pathname.startsWith("/artifactory/api/storage/") && u.searchParams.has("properties")))
    )
      return;
    if (
      r.status() >= 400 &&
      !(
        r.status() === 401 &&
        /^\/api\/v1\/auth\/(me|refresh)$/.test(u.pathname) &&
        /\/(login|logout)/.test(new URL(p.url()).pathname)
      )
    )
      errors.push(r.status() + " " + u.pathname + u.search.slice(0, 40));
  });
  if (native) {
    await p.goto(host.origin + "/login");
    await expect(p.locator("#username")).toBeVisible();
    await expect(p.locator("#password")).toBeVisible();
    await p.getByRole("button", { name: /Local demo/ }).click();
    await expect(p.locator(".ar-page h1").first()).toBeVisible();
    assert.equal(await p.evaluate(async () => (await (await fetch("/api/v1/auth/me")).json()).runtime), "indentiadb");
    assert.deepEqual(errors, [], "Errors during native sign-in");
  }
  for (const { url, pattern } of routes) {
    errors = [];
    const row = { width, locale, pattern, url, errors };
    results.push(row);
    try {
      if (url === "/login" || url === "/logout") {
        if (native && url === "/login") {
          // Verified during initial authentication above.
          row.title = "Sign in";
          continue;
        }
        // The demo starts signed in. Signing out opens its actual login form.
        await p.goto(host.origin + "/logout");
        await expect(p).toHaveURL((u) => u.pathname === "/login");
        await expect(p.locator("#username")).toBeVisible();
        await expect(p.locator("#password")).toBeVisible();
        row.title = "Sign in";
        if (native) {
          await p.getByRole("button", { name: /Local demo/ }).click();
          await expect(p.locator(".ar-page h1").first()).toBeVisible();
        }
        continue;
      }
      await p.goto(host.origin + url);
      if (pattern.includes("callback")) {
        await expect(p.locator('[role="alert"]')).toBeVisible();
        await expect(p.locator('a[href*="login"]')).toBeVisible();
        row.title = "Callback denial";
        continue;
      }
      if (pattern === "/docs/*") {
        await expect(p.locator(".docs-shell")).toBeVisible();
        await expect(p.locator(".docs-shell")).toContainText(/\S/);
        row.title = await p.title();
        row.disabled = false;
        row.controls = await p.locator("button:not(:disabled),a,input,select,textarea").count();
        continue;
      }
      const expected = native ? url.split("?")[0] : (redirects[url] ?? url.split("?")[0]);
      await expect(p).toHaveURL((u) => u.pathname === expected);
      await expect(p.locator(".ar-page")).toBeVisible();
      await expect(p.locator(".ar-page")).not.toContainText(/Loading…|Laden…/);
      await expect(p.locator(".ar-page")).toContainText(/\S/);
      await expect(p.locator(".ar-footer")).toHaveText(/^Arsenal v\d+\.\d+\.\d+.*Indentia$/);
      await p.evaluate(() => document.fonts.ready);
      await p.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
      const summary = await p.evaluate(() => {
        const c = document.querySelector("main"),
          body = document.querySelector(".ar-page");
        return {
          title: body.querySelector("h1")?.innerText ?? body.innerText.split("\n")[0],
          label: document.title,
          overflow: Math.max(c.scrollWidth - c.clientWidth, document.documentElement.scrollWidth - window.innerWidth),
          alerts: [...body.querySelectorAll("[role=alert]")].map((e) => e.innerText.slice(0, 100)),
          disabled: !!body.querySelector("[data-unavailable]"),
          controls: body.querySelectorAll("button:not(:disabled),a,input,select,textarea").length,
          animated: document.getAnimations().length,
        };
      });
      Object.assign(row, summary);
      if (native) {
        const hubAvailable =
          /^\/(models|datasets|discover|collections|ollama|import)(\/|$)/.test(expected) ||
          expected === "/admin/access-requests";
        const available =
          [
            "/",
            "/profile",
            "/models",
            "/admin/jobs",
            "/admin/supply-chain",
            "/admin/models",
            "/admin/oidc",
            "/search",
            "/artifacts",
            "/artifacts/",
          ].includes(expected) ||
          hubAvailable ||
          (/^\/(artifacts|repositories)\//.test(expected) && !expected.startsWith("/artifacts/auto-trashcan/"));
        if (summary.disabled === available) errors.push("Unexpected availability");
      }
      if (!summary.title || summary.overflow > 2 || summary.animated > 0) errors.push("Layout or heading");
      if (!summary.disabled && pattern !== "/*" && /Page not found|Pagina niet gevonden/i.test(summary.label))
        errors.push("Incorrect title");
      if (summary.alerts.some((a) => /Something went wrong|Er ging iets mis/i.test(a))) errors.push("Error state");
      if (!native && !summary.disabled && width > 1000) {
        const tabs = p.locator(".ar-page [role=tab]:visible:not([disabled]):not([aria-disabled=true])");
        const count = await tabs.count();
        row.tabs = 0;
        for (let i = 0; i < count; i++) {
          const tab = tabs.nth(i);
          if (!(await tab.isVisible())) continue;
          await tab.click({ timeout: 2000 });
          await expect(tab).toHaveAttribute("aria-selected", "true", { timeout: 1500 });
          await expect(p.locator(".ar-page")).not.toContainText(/Loading…|Laden…|Something went wrong/);
          row.tabs++;
        }
      }
    } catch (e) {
      errors.push(stripVTControlCharacters(e.message).slice(0, 180));
    }
    if (errors.length) console.log(width, url, JSON.stringify(errors).slice(0, 350));
  }
  await p.close();
}
try {
  console.log(patterns.length, "route patterns", routes.length, "examples");
  await Promise.all([run(1440, "en-US"), run(390, "nl-NL")]);
} finally {
  await browser.close();
}
if (process.env.SCREEN_REPORT) writeFileSync(process.env.SCREEN_REPORT, JSON.stringify(results, null, 2));
const failed = results.filter((s) => s.errors.length);
console.log(
  results.length,
  "checks",
  results.filter((s) => s.disabled).length,
  "unavailable",
  results.reduce((a, s) => a + (s.tabs || 0), 0),
  "tab selections",
  failed.length,
  "failures",
);
if (failed.length) process.exitCode = 1;
