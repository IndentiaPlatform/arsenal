import { expect, test } from "@playwright/test";

test("workspace switches theme, filters repositories and keeps the attribution in the footer", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await expect(page.locator("html")).toHaveClass(/dark/);
  await expect(page.getByRole("banner")).not.toContainText("Indentia");
  await expect(page.getByRole("contentinfo")).toContainText("Indentia");
  await page.getByRole("button", { name: /^Remote / }).click();
  await expect(page.getByRole("heading", { name: "Repositories · Remote" })).toBeVisible();
  await page.getByRole("button", { name: "Switch theme" }).click();
  await page.reload();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await expect(page.locator("html")).not.toHaveClass(/dark/);
  expect(await page.locator("body").evaluate((el) => el.getAnimations({ subtree: true }).length)).toBe(0);
});

test("mobile navigation opens identity settings and the issuer templates", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  await page.getByRole("button", { name: "Section navigation" }).click();
  await page
    .getByRole("navigation", { name: "Section navigation" })
    .getByRole("link", { name: "Administration" })
    .click();
  await page.getByRole("button", { name: "Section navigation" }).click();
  await page.getByRole("button", { name: "Identity providers" }).click();
  await page.getByRole("button", { name: "Add provider" }).click();
  await page.getByLabel("Template").selectOption("zitadel");
  await expect(page.getByLabel("Issuer URL")).toHaveValue("https://auth.indentia.ai");
  await page.getByLabel("Template").selectOption("keycloak");
  await expect(page.getByLabel("Issuer URL")).toHaveAttribute("placeholder", /realms/);
  await page.keyboard.press("Escape");
  expect(await page.locator("main").evaluate((el) => el.clientWidth === el.scrollWidth)).toBeTruthy();
});

test("scans, findings, policy validation and SBOM export", async ({ page }) => {
  await page.goto("/admin/scanning?project=alpha");
  await page.getByRole("button", { name: "Findings" }).click();
  await expect(page.getByText("Sample finding")).toBeVisible();
  await page.getByRole("button", { name: "Accept risk" }).click();
  await page.getByLabel("Reason").fill("Test review");
  await page.getByLabel("Expires").fill("2099-12-30T09:00");
  await page.getByRole("button", { name: "Confirm" }).click();
  await expect(page.getByText("Accepted")).toBeVisible();
  await page.getByRole("link", { name: "Policies", exact: true }).click();
  await expect(page).toHaveURL(/policies\?project=alpha$/);
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page.getByRole("button", { name: "Confirm" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.getByRole("button", { name: "Continue in JSON" }).click();
  await page.getByRole("button", { name: "Confirm" }).click();
  await expect(page.getByRole("alert")).toContainText("Enter a name");
  const box = page.getByLabel("JSON");
  await box.fill(JSON.stringify({ ...JSON.parse(await box.inputValue()), name: "review-policy" }));
  await page.getByRole("button", { name: "Confirm" }).click();
  await expect(page.getByRole("cell", { name: "review-policy", exact: true })).toBeVisible();
  await page.getByRole("link", { name: "Watches", exact: true }).click();
  await page.getByRole("button", { name: "Create", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name", { exact: true }).fill("release-watch");
  await dialog.getByLabel("Repository").selectOption("libs-release-local");
  await dialog.getByLabel("Policy").selectOption("review-policy");
  await dialog.getByRole("button", { name: "Confirm" }).click();
  await expect(page.getByRole("cell", { name: "release-watch", exact: true })).toBeVisible();
  await page.getByRole("link", { name: "Policies", exact: true }).click();
  await page.getByRole("button", { name: "Edit" }).click();
  await expect(dialog.getByLabel("JSON")).toHaveValue(/review-policy/);
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "SBOM", exact: true }).click();
  await page.getByRole("button", { name: "Generate SBOM" }).click();
  await page.getByLabel("UUID").fill("10000000-0000-4000-8000-000000000001");
  await page.getByRole("button", { name: "Confirm" }).click();
  await page.getByRole("button", { name: "Download", exact: true }).click();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Confirm" }).click();
  expect((await download).suggestedFilename()).toMatch(/\.json$/);
});

test("manual evaluations send only explicitly entered facts", async ({ page }) => {
  const submissions: unknown[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/applications/pay/evaluations")) submissions.push(r.postDataJSON());
  });
  await page.goto("/governance?project=alpha");
  await page.getByRole("button", { name: "Manual evaluation" }).click();
  const dialog = page.getByRole("dialog");
  const save = dialog.getByRole("button", { name: "Record evaluation" });
  await save.click();
  await expect(dialog.getByLabel("Release bundle")).toBeFocused();
  for (const [label, value] of Object.entries({
    "Release bundle": "payments",
    Version: "2.1",
    Stage: "test",
    "Critical CVEs": "3",
    "High CVEs": "1",
    "Medium CVEs": "0",
    Licenses: "MIT, Apache-2.0",
    "Evidence types": "sbom",
  })) {
    await dialog.getByLabel(label).fill(value);
  }
  await save.click();
  await expect(dialog.getByLabel("Signed")).toBeFocused();
  expect(submissions).toEqual([]);
  await dialog.getByLabel("Signed").selectOption("no");
  await save.click();
  await expect(page.getByText("payments 2.1 · test")).toBeVisible();
  expect(submissions).toEqual([
    {
      release_bundle_name: "payments",
      release_bundle_version: "2.1",
      stage: "test",
      facts: {
        critical_vulns: 3,
        high_vulns: 1,
        medium_vulns: 0,
        licenses: ["MIT", "Apache-2.0"],
        evidence_types: ["sbom"],
        signed: false,
      },
    },
  ]);
});

test("review a report, a time-limited CVE exception and a staged package", async ({ page }) => {
  await page.goto("/admin/scanning/reports?project=alpha");
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  const dialog = page.getByRole("dialog");
  await button("Create").click();
  await dialog.getByLabel("Name", { exact: true }).fill("pre-release");
  await dialog.getByLabel("Repository").fill("libs-release-local");
  await button("Confirm").click();
  await button("Abort").click();
  await button("Confirm").click();
  await expect(page.getByRole("cell", { name: "aborted" })).toBeVisible();
  await button("Delete pre-release").click();
  await button("Confirm").click();
  await expect(page.getByRole("cell", { name: "aborted" })).toHaveCount(0);
  await page.getByRole("link", { name: "Ignore rules" }).click();
  await button("Create").click();
  await dialog.getByLabel("CVE", { exact: true }).fill("CVE-2025-1234");
  await expect(dialog.getByLabel("Project key")).toHaveValue("alpha");
  await dialog.getByLabel("Reason").fill("Exception test");
  await dialog.getByLabel("Expires").fill("2099-12-30T09:00");
  await button("Confirm").click();
  await expect(page.getByRole("cell", { name: "Exception test", exact: true })).toBeVisible();
  await button("Delete Exception test").click();
  await button("Confirm").click();
  await expect(page.getByRole("cell", { name: "Exception test", exact: true })).toHaveCount(0);
  await page.getByRole("link", { name: "Curation", exact: true }).click();
  await page.getByLabel("Staging repository UUID").fill("20000000-0000-4000-8000-000000000002");
  await button("Apply").click();
  await button("Block").click();
  await button("Confirm").click();
  await expect(page.getByRole("cell", { name: "blocked" })).toBeVisible();
});

test("a model sync uses a configured MatrixHub source without exposing the upstream token", async ({ page }) => {
  await page.goto("/admin/models");
  await expect(page.locator("#model-source")).toHaveValue("MatrixHub");
  await page.getByLabel("Model", { exact: true }).fill("org/test-model");
  const start = page.waitForRequest((r) => r.method() === "POST" && r.url().endsWith("/api/v1/models/sync"));
  await page.getByRole("button", { name: "Start sync" }).click();
  expect((await start).postDataJSON()).toEqual({
    repository: "models",
    source: "MatrixHub",
    model: "org/test-model",
    revision: "main",
  });
  await page.getByRole("button", { name: "Review snapshot" }).first().click();
  await page.locator("main details summary").filter({ hasText: "(1)" }).click();
  await expect(page.getByText(/weights\.safetensors/)).toBeVisible();
});

test("workspace rail and section navigation collapse independently and persist", async ({ page }) => {
  await page.goto("/");
  const rail = page.locator("aside .ar-rail");
  const footer = page.getByRole("contentinfo");
  await expect(footer).toHaveText(/^Arsenal v\d+\.\d+\.\d+.*Indentia$/);
  await expect(footer).not.toContainText(/dev|Testgegevens|Demo data/i);
  await rail.getByRole("button", { name: "Expand workspaces" }).click();
  await expect(rail.getByText("Platform")).toBeVisible();
  await page.getByRole("button", { name: "Toggle sidebar" }).click();
  await page.reload();
  await expect(rail.getByText("Platform")).toBeVisible();
  await expect(page.locator("aside .ar-nav")).toBeHidden();
  await rail.getByRole("button", { name: "Collapse workspaces" }).click();
  await expect(rail.getByText("Platform")).toBeHidden();
  await page.getByRole("button", { name: "Toggle sidebar" }).click();
  await expect(page.locator("aside .ar-nav")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Section navigation" }).click();
  const drawer = page.getByRole("dialog");
  await drawer.getByRole("button", { name: "Expand workspaces" }).click();
  await expect(drawer.getByRole("button", { name: "Collapse workspaces" })).toBeVisible();
  expect(await drawer.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThan(2);
  await page.keyboard.press("Escape");
});
