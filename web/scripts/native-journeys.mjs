// Run only with the disposable --local issuer, worker, storage and seeded inventory.
import { chromium, expect } from "@playwright/test";
import { createHash, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const host = new URL(process.env.SCREEN_URL || "https://127.0.0.1:15249");
assert.equal(host.hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
const page = await browser.newPage({
  ignoreHTTPSErrors: true,
  locale: "en-US",
  viewport: { width: 1376, height: 890 },
});
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
const button = (name) => page.getByRole("button", { name, exact: true });
const goto = (url) => page.goto(host.origin + url);
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const download = async (link) => {
  const [file] = await Promise.all([page.waitForEvent("download"), link.click()]);
  assert.equal(await file.failure(), null);
  return readFileSync(await file.path());
};
const waitForTask = async () => {
  await expect(page).toHaveURL(/[?]id=/);
  await expect(page.getByRole("region", { name: "Job details" })).toContainText("completed", { timeout: 14500 });
};
page.setDefaultTimeout(7500);
try {
  await goto("/");
  await button("Sign in with Local demo").click();
  await expect(page.getByRole("heading", { name: "Artifacts", exact: true })).toBeVisible();
  const me = await page.evaluate(() =>
    fetch("/api/v1/auth/me")
      .then((r) => r.json())
      .then(({ username, is_admin, runtime }) => ({ username, is_admin, runtime })),
  );
  assert.deepEqual(me, { username: "operator", is_admin: true, runtime: "indentiadb" });
  await expect(page.getByRole("contentinfo")).toHaveText(/^Arsenal v\d+\.\d+\.\d+.*Indentia$/);
  await button("Expand workspaces").click();
  await page.reload();
  await expect(button("Collapse workspaces")).toHaveAttribute("aria-expanded", "true");
  await button("Toggle sidebar").click();
  await expect(page.locator("aside .ar-nav")).toBeHidden();
  await button("Toggle sidebar").click();
  await button("Collapse workspaces").click();
  console.log("Admin sign-in, version, both fold controls and persistence OK");
  const fixture = readFileSync("../registry/example.json");
  const sha = hash(fixture);
  const file = page.getByRole("row").filter({ hasText: "example.json" }).first();
  await expect(file).toBeVisible();
  assert.equal(hash(await download(file.getByRole("link", { name: /Download/ }))), sha);
  await page.locator("select").first().selectOption("quick");
  await page.locator("[name=name]").fill(sha);
  await page.locator("[name=repo]").fill("inventory");
  const quick = page.waitForResponse((r) => r.url().includes("/search/quick?"));
  await button("Search").click();
  assert.equal((await quick).status(), 200);
  await file.getByRole("link", { name: "Job", exact: true }).click();
  await expect(page.locator("input[name=sha256]")).toHaveValue(sha);
  await button("Verify integrity").click();
  await waitForTask();
  await expect(page.getByText("Integrity verified", { exact: true })).toBeVisible();
  console.log("File download, SHA-256, quick search and integrity worker OK");
  await goto("/");
  await file.getByRole("link", { name: "Job", exact: true }).click();
  await button("Publish inventory").click();
  await waitForTask();
  await expect(page.locator("pre")).toContainText('"revision"');
  console.log("Publish inventory job OK");
  await goto("/admin/supply-chain");
  await page
    .getByRole("button", { name: /^[a-f0-9]{12}…$/ })
    .first()
    .click();
  for (const kind of ["applications", "rebuilds", "suppliers", "licenses", "rejected"]) {
    await page.locator("select").first().selectOption(kind);
    const get = page.waitForResponse((r) => r.url().endsWith("/" + kind));
    await button("View report").click();
    const res = await get;
    assert.equal(res.status(), 200);
    const body = await res.json();
    assert(body.rows.length > 0);
    await expect(page.getByText(body.rows.length + " results", { exact: true })).toBeVisible();
    await expect(page.locator("tbody tr")).toHaveCount(body.rows.length);
    console.log(kind, body.rows.length, "rows match the published graph");
  }
  await button("Queue report").click();
  await waitForTask();
  await expect(page.locator("pre")).toContainText('"rows"');
  console.log("Queued report completed");
  await goto("/");
  const testName = "ui-" + randomUUID() + ".txt";
  const bytes = Buffer.from(testName);
  await page.locator("[name=repository]").fill("inventory");
  await page.locator("[name=file]").setInputFiles({ name: testName, mimeType: "text/plain", buffer: bytes });
  await button("Upload").click();
  await expect(page.getByText(hash(bytes), { exact: true })).toBeVisible();
  await goto("/");
  await expect(file).toBeVisible();
  await expect(page.locator("table")).not.toContainText(testName);
  console.log("New upload verified and held pending review");
  await goto("/admin/models");
  await expect(page.locator("#model-source")).toHaveValue("LOCAL_TEST");
  const repo = "test-" + randomUUID().slice(0, 8);
  await page.locator("#model-repo").fill(repo);
  await page.locator("#model-id").fill("test-user/tiny");
  await button("Start sync").click();
  await button("Review snapshot").first().click({ timeout: 20000 });
  const manifest = await download(page.getByRole("link", { name: "Manifest JSON" }));
  const parsed = JSON.parse(manifest.toString());
  assert.equal(parsed.files.length, 3);
  await expect(page.getByText(hash(manifest), { exact: true })).toBeVisible();
  await page.locator("summary").filter({ hasText: "Attach report" }).click();
  await page.locator("[name=profile]").fill("local-inspection");
  await page.locator("[name=report]").fill(hash("local smoke check"));
  await button("Add evidence").click();
  await expect(page.getByText("Evidence attached")).toBeVisible();
  await button("Release snapshot").click();
  await button("Confirm release").click();
  await expect(button("Revoke snapshot")).toBeVisible();
  await page.locator("summary").filter({ hasText: "(3)" }).click();
  const artifact = await download(page.getByRole("link", { name: "config.json", exact: true }));
  assert.equal(hash(artifact), parsed.files.find((f) => f.path === "config.json").sha256);
  await button("Revoke snapshot").click();
  await button("Confirm revoke").click();
  await expect(button("Release snapshot")).toBeVisible();
  await expect(page.getByRole("link", { name: "config.json", exact: true })).toHaveCount(0);
  console.log("Model import, three file manifest, evidence, release, checked HF download and revoke OK");
  await goto("/admin/oidc");
  await expect(page.getByText("Local demo · Configured")).toBeVisible();
  await goto("/profile");
  await expect(page.getByText("Administrator", { exact: true })).toBeVisible();
  await button("User menu").click();
  await page.getByText("Sign out", { exact: true }).click();
  await expect(page.locator("#username")).toBeVisible();
  assert.deepEqual(errors, []);
  console.log("Access, identity provider and sign out OK");
} catch (e) {
  console.error((await page.locator("main").innerText()).slice(-450));
  throw e;
} finally {
  await browser.close();
}
