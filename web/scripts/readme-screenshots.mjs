/* global document */
// Capture the README screenshots from the locally seeded --local registry
// (`node scripts/native-oidc.mjs --local`). Never contacts an external provider.
// Usage: node scripts/readme-screenshots.mjs [outDir]
import { chromium, expect } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const origin = process.env.ARSENAL_ORIGIN || "https://127.0.0.1:15249";
const out = process.argv[2] || "../docs/screenshots";
mkdirSync(out, { recursive: true });
const browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
const page = await browser.newPage({
  ignoreHTTPSErrors: true,
  locale: "en-US",
  viewport: { width: 1440, height: 900 },
  deviceScaleFactor: 1,
});
page.setDefaultTimeout(8000);
const settle = async () => {
  await page.waitForLoadState("networkidle");
  await page.evaluate(() => document.fonts.ready);
  await expect(page.locator("main [role=alert]")).toHaveCount(0);
};
const shot = async (name, route) => {
  if (route) await page.goto(origin + route);
  await expect(page.locator("main h1").first()).toBeVisible();
  await settle();
  await page.screenshot({ path: join(out, name + ".png") });
  console.log("captured", name, page.url().replace(origin, ""));
};
try {
  await page.goto(origin + "/");
  await page.getByRole("button", { name: "Sign in with Local demo", exact: true }).click();
  await shot("artifacts");
  await shot("containers", "/containers");
  // Open the first repository that has images, for the tags and activity views.
  const repo = page.locator('main a[href^="/containers/"]').first();
  const href = await repo.getAttribute("href");
  if (href) {
    await shot("container-activity", href);
    await shot("container-tags", href + "/tags");
  }
  await shot("models", "/admin/models");
  await shot("supply-chain", "/admin/supply-chain");
  await shot("search", "/search");
  await shot("docs", "/docs");
} finally {
  await browser.close();
}
