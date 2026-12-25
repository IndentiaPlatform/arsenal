import { expect, test } from "@playwright/test";

// These catalog entries belong to the local mock registry.
test.skip(Boolean(process.env.E2E_BASE_URL), "Uses the fixture registry");

for (const [locale, width] of [["nl", 1440], ["en", 390]] as const) {
  test.describe(`recent publications at ${width}px`, () => {
    test.use({ locale, viewport: { width, height: 980 } });

    test("opens the selected package version and image tag", async ({ page }, testInfo) => {
      await page.goto("/");
      const packages = page.getByRole("region", { name: locale === "nl" ? "Recente pakketten" : "Recent packages" });
      const images = page.getByRole("region", { name: locale === "nl" ? "Recente containerimages" : "Recent container images" });
      for (const section of [packages, images]) {
        await expect(section.getByRole("link").first()).toBeVisible();
        expect(await section.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
      }
      await page.screenshot({ path: testInfo.outputPath("overview.png") });
      for (const section of [packages, images]) {
        const link = section.getByRole("link").first();
        const target = await link.getAttribute("href");
        const version = await link.locator("code").innerText();
        expect(target).toMatch(/^\/packages\/[^/]+\/[^/]+\/[^/]+$/);
        await link.click();
        await expect(page).toHaveURL(target!);
        await expect(page.getByText(version, { exact: true }).first()).toBeVisible();
        await page.goBack();
      }
    });
  });
}
