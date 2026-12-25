// Run through scripts/indentiadb/registry-ha.mjs --ui with a fresh web/dist.
import { chromium, expect } from "@playwright/test";
import { preview } from "vite";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { API_PREFIXES } from "../src/api/prefixes.ts";

export async function checkRegistryUI(backend, password) {
  assert(/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(backend));
  const app = await preview({
    root: fileURLToPath(new URL("../", import.meta.url)),
    configFile: false,
    envDir: false,
    preview: {
      host: "127.0.0.1",
      port: 0,
      proxy: Object.fromEntries(API_PREFIXES.map((prefix) => [prefix, { target: backend }])),
    },
  });
  let browser;
  try {
    browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
    const page = await browser.newPage({ locale: "en-US", viewport: { width: 1376, height: 890 } });
    page.setDefaultTimeout(12000);
    const origin = "http://127.0.0.1:" + app.httpServer.address().port;
    const go = (path) => page.goto(origin + path);
    const button = (name) => page.getByRole("button", { name, exact: true });
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.name));
    page.on("response", (response) => {
      if (response.status() >= 500) errors.push(response.status() + " " + new URL(response.url()).pathname);
    });

    await go("/login");
    await page.locator("#username").fill("admin");
    await page.locator("#password").fill(password);
    await button("Sign in").click();
    await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible({ timeout: 15000 });
    console.log("Signed in to the full runtime.");

    await go("/admin/settings");
    for (const label of ["Enable read-only mode", "Resume writes"]) {
      await page.getByRole("button", { name: label }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Confirm" }).click();
    }
    await expect(page.getByRole("button", { name: "Enable read-only mode" })).toBeEnabled();
    console.log("Confirmed maintenance and resumed writes.");

    await go("/admin/repositories/local/docker-hosted/edit?tab=advanced");
    const tags = page.getByLabel("Immutable tags", { exact: true });
    await tags.fill("v*");
    await button("Save container policy").click();
    await expect(page.getByText("Container policy saved.")).toBeVisible();
    await page.reload();
    await expect(tags).toHaveValue("v*");
    await expect(page.getByLabel("When an image is missing, fetch via")).toBeVisible();
    console.log("Saved tag policy, reloaded and found routing.");

    await go("/admin/tokens");
    await button("Project robots").click();
    await button("New robot").click();
    await page.getByLabel("Robot name").fill("reader");
    await page.getByLabel("Harbor project").selectOption("docker-hosted");
    await button("Create robot").click();
    await button("Done").click();
    await page.getByRole("button", { name: /^Revoke .*reader$/ }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Revoke", exact: true }).click();
    await expect(page.getByText("No project robots yet.")).toBeVisible();
    console.log("Created and revoked a project robot.");

    await go("/admin/monitoring/transfers");
    await page.getByText("Servers and replication subscriptions").click();
    await expect(page.getByLabel("HTTPS URL")).toBeVisible();
    await go("/builds");
    await button("Container builds").click();
    await expect(page.getByText(/No build plans configured/)).toBeVisible();
    await go("/distribution");
    await page.getByRole("tab", { name: "Dragonfly preheat" }).click();
    await expect(page.getByText("Preheat an OCI image", { exact: true })).toBeVisible();
    await page.getByRole("tab", { name: "External registries" }).click();
    await expect(page.getByText("Copy an OCI image to an external registry")).toBeVisible();

    await button("Nederlands").click();
    await expect(page.getByText("OCI-image naar een externe registry kopiëren")).toBeVisible();
    await page.setViewportSize({ width: 390, height: 844 });
    const checkWidth = async () => {
      const main = page.locator("main");
      await expect.poll(() => main.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(1);
    };
    await checkWidth();
    await go("/admin/repositories/local/docker-hosted/edit?tab=advanced");
    await expect(page.getByLabel("Onwijzigbare tags", { exact: true })).toHaveValue("v*");
    await expect(page.getByLabel("Bij ontbrekend image ophalen via")).toBeVisible();
    await checkWidth();
    await go("/admin/settings");
    await expect(page.getByRole("button", { name: "Alleen-lezen inschakelen" })).toBeEnabled();
    await checkWidth();
    console.log("Verified Dutch mobile distribution, repository settings and write access.");
    assert.deepEqual(errors, []);
    console.log("Passed registry UI with local Arsenal and IndentiaDB.");
  } finally {
    await browser?.close();
    await app.close();
  }
}
