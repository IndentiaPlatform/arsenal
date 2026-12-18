/* global document, window */
// Run only with the locally seeded --local registry. Never contact an external provider.
import { chromium, expect } from "@playwright/test";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { join } from "node:path";
const origin = "https://127.0.0.1:15249";
const org = "studio-" + randomUUID().slice(0, 6);
const base = "/containers/" + org + "/api";
const browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
const errors = [];
const page = await browser.newPage({
  ignoreHTTPSErrors: true,
  locale: "en-US",
  viewport: { width: 1440, height: 900 },
});
page.setDefaultTimeout(5800);
page.on("pageerror", (e) => errors.push(e.message));
page.on("response", (r) => {
  if (r.status() >= 400 && r.status() !== 401) errors.push([new URL(r.url()).pathname, r.status()]);
});
const button = (name) => page.getByRole("button", { name, exact: true });
const goto = (url) => page.goto(origin + url);
const dialog = page.getByRole("dialog");
async function submit(label, fields = {}, name = "Save") {
  await button(label).first().click();
  await expect(dialog).toBeVisible();
  for (const [key, value] of Object.entries(fields)) await dialog.locator('[name="' + key + '"]').fill(value);
  await dialog.getByRole("button", { name, exact: true }).click();
  await expect(dialog).not.toBeVisible();
}
const tab = async (name) =>
  page.getByRole("navigation", { name: "OCI" }).getByRole("link", { name, exact: true }).click();
const shot = async (key) => {
  if (process.env.OCI_SCREENSHOTS)
    await page.screenshot({ path: join(process.env.OCI_SCREENSHOTS, "arsenal-" + key + ".png") });
};
try {
  await goto("/");
  await button("Sign in with Local demo").click();
  await expect(page.locator("main h1").first()).toBeVisible();
  await page.locator(".ar-nav").getByRole("button", { name: "Organizations", exact: true }).click();
  await submit("New organization", { org, description: "Release engineering" });
  await expect(page).toHaveURL(origin + "/organizations/" + org);
  await tab("Teams and members");
  await submit("New team", { team: "maintainers" });
  await submit("Add member", { account: "operator" });
  await tab("Repositories");
  await submit("New repository", { repo: "api", description: "Service images" });
  await expect(page).toHaveURL(origin + base);
  await tab("Access");
  await submit("Grant team access");
  await expect(page.getByRole("cell", { name: "maintainers" })).toBeVisible();
  await tab("Builds");
  await submit("New build", { source: "inventory", path: "example.json", tag: "v1" }, "Start build");
  await page.getByText("Completed", { exact: true }).first().click();
  await expect(page.locator("pre")).toContainText("Published v1");
  await shot("builds");
  await tab("Tags");
  await submit("Add tag", { tag: "latest" });
  await expect(page.getByRole("link", { name: "latest", exact: true })).toBeVisible();
  await submit("Protect");
  await submit("Unlock");
  await shot("tags");
  await submit("Delete", {}, "Confirm");
  await tab("Tag history");
  await submit("Restore");
  await tab("Tags");
  await expect(page.locator(".cr-grid tbody tr")).toHaveCount(2);
  await page.getByRole("link", { name: "v1", exact: true }).click();
  await expect(page.locator("pre")).toContainText("application/vnd.oci.image");
  const imagePath = new URL(page.url()).pathname;
  await shot("image");
  await tab("Usage logs");
  await page.getByPlaceholder("Account, path or digest").fill("operator");
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: /JSON ·/ }).click(),
  ]);
  const events = JSON.parse(readFileSync(await download.path(), "utf8"));
  for (const kind of ["build", "restore", "protect", "delete", "tag", "teamGrant"])
    assert.ok(
      events.some((e) => e.action === kind),
      kind,
    );
  await tab("Activity");
  await page.getByRole("combobox", { name: "Period" }).selectOption("7");
  await expect(page.locator(".cr-chart button")).toHaveCount(7);
  await page.locator(".cr-chart button").last().click();
  await expect(page.locator(".cr-chart button").last()).toHaveAttribute("aria-pressed", "true");
  await shot("activity");
  await tab("Notifications");
  await page.getByLabel("build", { exact: true }).check();
  await button("Mark all read").click();
  await expect(button("Mark all read")).toBeDisabled();
  await goto("/organizations/" + org);
  await submit("New repository", { repo: "mirror" });
  await tab("Mirroring");
  await submit("Configure mirror", { tag: "v*" }, "Sync now");
  await tab("Tags");
  await expect(page.getByRole("link", { name: "v1", exact: true })).toBeVisible();
  await expect(page.locator(".cr-grid tbody tr")).toHaveCount(1);
  await goto("/containers");
  await expect(page.getByText(org + "/api", { exact: true }).first()).toBeVisible();
  await shot("repos");
  await button("Star " + org + "/api").click();
  await page.reload();
  await expect(button("Star " + org + "/api")).toHaveAttribute("aria-pressed", "true");
  for (const [route, item] of [["/container-builds", "Build triggers"], [base + "/settings", "Garbage collection"]]) {
    await goto(route);
    await expect(page.getByText("Not available in this runtime")).toBeVisible();
    await expect(page.getByText(item, { exact: true })).toBeVisible();
  }
  const routes = [
    "/organizations",
    "/containers",
    "/usage-logs",
    "/container-builds",
    ...["", "/activity", "/logs", "/teams", "/settings"].map((k) => "/organizations/" + org + k),
    ...["", "/tags", "/images", "/history", "/builds", "/logs", "/inbox", "/mirror", "/access", "/settings"].map(
      (k) => base + k,
    ),
    imagePath,
  ];
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 885 });
    if (width === 390) await page.evaluate(() => localStorage.setItem("arsenal.locale", "nl"));
    for (const route of routes) {
      await goto(route);
      await expect(page.locator(".cr h1").first()).toBeVisible();
      await expect(page.locator(".cr [role=alert]")).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready);
      const failures = await page.evaluate(() => {
        const main = document.querySelector("main");
        return [
          Math.max(0, main.scrollWidth - main.clientWidth, document.documentElement.scrollWidth - window.innerWidth),
          document.getAnimations().length,
        ];
      });
      if (failures[0] > 2 || failures[1]) errors.push([width, route, failures]);
      if (width === 390 && [base, base + "/tags", "/containers"].includes(route))
        await shot("phone-" + route.split("/").pop());
    }
    console.log(width, routes.length, "screens", await page.locator(".cr h1").first().innerText());
  }
  console.log(
    "Created",
    org,
    "and verified access, build output, tag history, restore, JSON export, activity, favorites and deep links",
  );
  assert.deepEqual(errors, []);
} catch (e) {
  await shot("failure");
  console.log(page.url(), errors, (await page.locator("body").innerText()).slice(-800));
  throw e;
} finally {
  await browser.close();
}
