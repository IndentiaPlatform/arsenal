import { expect, test } from "@playwright/test";

// Runs against `pnpm dev:mock` (msw in the browser) by default.
test("overview renders inside the Arsenal shell @smoke", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await expect(page.getByText("Arsenal").first()).toBeVisible();
});

test("artifact browser: repository → folder → file with details @smoke", async ({ page }) => {
  await page.goto("/artifacts");
  const browser = page.getByRole("region", { name: "Repository browser" });
  const tree = browser.getByRole("navigation", { name: "Repositories" });
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/$/);
  await expect(tree.getByRole("button", { name: /^libs-release-local/ })).toHaveAttribute("aria-current", "page");
  await browser.getByRole("table").getByRole("button", { name: "com", exact: true }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/com\/$/);
  await browser.getByRole("table").getByRole("button", { name: "example-1.0.jar", exact: true }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/com\/example-1\.0\.jar$/);
  await expect(page.getByRole("region", { name: "Details" }).getByText("1 KB")).toBeVisible();
  await page.getByRole("searchbox", { name: "Filter repositories" }).fill("npm");
  await tree.getByRole("button", { name: /^npm-remote/ }).click();
  await browser.getByRole("table").getByRole("button", { name: "lodash", exact: true }).click();
  await expect(browser.getByRole("button", { name: /lodash-4\.17\.20\.tgz.*not cached/ })).toBeVisible();
});

test("item details: General, Effective permissions and Builds tabs @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar");
  const details = page.getByRole("region", { name: "Details" });
  await expect(details.getByRole("region", { name: "Checksums" }).getByText("Checksums match")).toBeVisible();
  await expect(details.getByRole("region", { name: "Dependency declaration" }).getByText(/<artifactId>demo/)).toBeVisible();
  await details.getByRole("tab", { name: "Effective permissions" }).click();
  await expect(details.getByRole("cell", { name: "release-admins" })).toBeVisible();
  await details.getByRole("tab", { name: "Builds" }).click();
  await expect(details.getByRole("link", { name: "arsenal-backend" })).toBeVisible();
});

// A full page load restarts the in-browser msw state (signed in), so the
// whole flow stays inside one load.
test("sign out, then sign in again @smoke", async ({ page }) => {
  await page.goto("/logout");
  await expect(page.getByRole("heading", { name: "Sign in to Arsenal" })).toBeVisible();
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("password");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
});

test("shell: switch to Administration and scope by project @smoke", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await page.getByRole("combobox", { name: "Project scope" }).click();
  await page.getByRole("option", { name: "Alpha" }).click();
  await expect(page).toHaveURL(/\?project=alpha$/);
  await page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "Artifacts" }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/\?project=alpha$/);
  const repos = page.getByRole("region", { name: "Repository browser" }).getByRole("navigation", { name: "Repositories" });
  await expect(repos.getByRole("button", { name: /^libs-release-local/ })).toBeVisible();
  await expect(repos.getByRole("button", { name: /^pypi-local/ })).toHaveCount(0);
  await page.getByRole("link", { name: "Administration" }).first().click();
  await expect(page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "Monitoring" })).toBeVisible();
});

test("header search: Enter opens results, Ctrl+K opens the palette @smoke", async ({ page }) => {
  await page.goto("/");
  const header = page.getByRole("banner").first();
  await header.getByRole("textbox", { name: "Search everything…" }).fill("example");
  await header.getByRole("textbox", { name: "Search everything…" }).press("Enter");
  await expect(page).toHaveURL(/\/search\?q=example$/);
  await expect(page.getByRole("navigation", { name: "Results per type" })).toBeVisible();
  await page.getByRole("region", { name: "Search results" }).getByRole("link", { name: "example-1.0.jar", exact: true }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/com\/example-1\.0\.jar$/);
  await page.keyboard.press("Control+k");
  const dialog = page.getByRole("dialog", { name: "Search Arsenal" });
  await dialog.getByRole("combobox").fill("nightly");
  await dialog.getByRole("option", { name: "nightly", exact: true }).click();
  await expect(page).toHaveURL(/\/builds\/nightly$/);
});

test("artifact properties: add and delete a property @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar");
  const details = page.getByRole("region", { name: "Details" });
  await details.getByRole("tab", { name: "Properties" }).click();
  const panel = details.getByRole("region", { name: "Properties" });
  await expect(panel.getByRole("cell", { name: "build.name", exact: true })).toBeVisible();
  await panel.getByRole("button", { name: "Add property" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a property" });
  await dialog.getByRole("textbox", { name: "Name" }).fill("release.channel");
  await dialog.getByRole("textbox", { name: "Values" }).fill("stable, lts");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(panel.getByRole("cell", { name: "release.channel", exact: true })).toBeVisible();
  await panel.getByRole("button", { name: "Delete release.channel" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(panel.getByRole("cell", { name: "release.channel", exact: true })).toHaveCount(0);
});

test("package info: container tag tabs and PyPI info @smoke", async ({ page }) => {
  await page.goto("/artifacts/docker-local/app/multi/?details=1");
  const details = page.getByRole("region", { name: "Details" });
  await details.getByRole("tab", { name: "Manifest list" }).click();
  const list = details.getByRole("region", { name: "Manifest list" });
  await expect(list.getByText("Not stored", { exact: true })).toBeVisible();
  await list.getByRole("link", { name: "linux/amd64" }).click();
  await expect(page).toHaveURL(/\/artifacts\/docker-local\/app\/sha256(%3A|:)a+\/manifest\.json$/);
  await page.goto("/artifacts/docker-local/app/1.0/manifest.json");
  await details.getByRole("tab", { name: "Layers" }).click();
  await expect(details.getByRole("region", { name: "Layers" }).getByText("COPY app /usr/local/bin/app # buildkit")).toBeVisible();
  await page.goto("/artifacts/pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl");
  await details.getByRole("tab", { name: "PyPI info" }).click();
  await expect(details.getByRole("region", { name: "PyPI info" }).getByText("Python HTTP for Humans.")).toBeVisible();
});

test("artifact actions: dry-run copy, copy, then delete @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar");
  const bar = page.getByRole("toolbar", { name: "Actions for demo-1.2.0.jar" });
  await expect(bar.getByRole("link", { name: "Download" })).toHaveAttribute("href", /\/artifactory\/libs-release-local\/org\/acme/);
  await bar.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menuitem", { name: "Copy…" }).click();
  const dialog = page.getByRole("dialog", { name: "Copy demo-1.2.0.jar" });
  await dialog.getByRole("combobox", { name: "Target repository" }).selectOption("libs-federated");
  await dialog.getByRole("textbox", { name: "Target path" }).fill("copies/demo.jar");
  await dialog.getByRole("button", { name: "Dry run" }).click();
  await expect(dialog.getByText("Dry run: nothing was changed.")).toBeVisible();
  await dialog.getByRole("button", { name: "Copy", exact: true }).click();
  await expect(page.getByText(/^Copied libs-release-local\/.* to libs-federated\/copies\/demo\.jar\.$/)).toBeVisible();
  await bar.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/org\/acme\/demo\/1\.2\.0\/$/);
});

test("deploy: upload a file with a property and open it @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-federated/");
  await page.getByRole("region", { name: "Repository browser" }).getByRole("button", { name: "Deploy…" }).click();
  const dialog = page.getByRole("dialog", { name: "Deploy to libs-federated" });
  await dialog.getByRole("textbox", { name: "Target folder" }).fill("tools");
  await dialog.getByRole("textbox", { name: "Property 1 name" }).fill("team");
  await dialog.getByRole("textbox", { name: "Property 1 values" }).fill("web");
  await dialog
    .getByLabel("Drop files here or click to choose files to deploy")
    .setInputFiles({ name: "tool.sh", mimeType: "text/plain", buffer: Buffer.from("echo hi\n") });
  await expect(dialog.getByText("libs-federated/tools/tool.sh")).toBeVisible();
  await expect(dialog.getByText("tool.sh: Deployed", { exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Close" }).last().click();
  await expect(page.getByText("Deployed libs-federated/tools/tool.sh.")).toBeVisible();
  await expect(page).toHaveURL(/\/artifacts\/libs-federated\/tools\/tool\.sh$/);
});

test("trash can: restore a deleted item, then empty the trash @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-release-local/");
  await page.getByRole("navigation", { name: "Repositories" }).getByRole("button", { name: "Trash can" }).click();
  await expect(page).toHaveURL(/\/artifacts\/auto-trashcan\/$/);
  await page.goto("/artifacts/auto-trashcan/libs-release-local/old/");
  const items = page.getByRole("region", { name: "Deleted items" });
  await expect(items.getByText("libs-release-local/old/old-0.9.jar")).toBeVisible();
  await items.getByRole("button", { name: "Restore old-0.9.jar…" }).click();
  await page.getByRole("dialog", { name: "Restore old-0.9.jar" }).getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("Restored libs-release-local/old/old-0.9.jar to libs-release-local/old/old-0.9.jar.")).toBeVisible();
  await page.goto("/artifacts/auto-trashcan/");
  await page.getByRole("region", { name: "Details" }).getByRole("button", { name: "Empty trash can…" }).click();
  await page.getByRole("alertdialog", { name: "Empty the trash can?" }).getByRole("button", { name: "Empty trash can" }).click();
  await expect(page.getByText("The trash can was emptied.")).toBeVisible();
  await expect(page.getByText("The trash can is empty")).toBeVisible();
});

test("set me up: repository snippets with a generated token, then build info @smoke", async ({ page }) => {
  await page.goto("/artifacts/libs-release-local/");
  await page.getByRole("region", { name: "Repository browser" }).getByRole("button", { name: "Set me up" }).click();
  const dialog = page.getByRole("dialog", { name: "Set me up" });
  await expect(dialog.getByText(/<password><TOKEN><\/password>/)).toBeVisible();
  await dialog.getByRole("switch", { name: "Generate a token and put it into the snippets" }).click();
  await expect(dialog.getByText(/generated, valid for/)).toBeVisible();
  await expect(dialog.getByText(/<password>mock-token<\/password>/)).toBeVisible();
  await dialog.getByRole("tab", { name: "Deploy" }).click();
  await expect(dialog.getByText("mvn deploy")).toBeVisible();
  await dialog.getByRole("combobox", { name: "Set up" }).selectOption({ label: "Build info upload" });
  await dialog.getByRole("tab", { name: "Upload" }).click();
  await expect(dialog.getByText(/jf rt build-publish/)).toBeVisible();
});

test("packages: list, versions, skill overview and the build run with its CI link @smoke", async ({ page }) => {
  await page.goto("/packages");
  await page.getByRole("textbox", { name: "Filter packages" }).fill("pdf");
  await page.getByRole("link", { name: "pdf-tools" }).click();
  await page.getByRole("link", { name: "1.0.0" }).click();
  await expect(page.getByRole("heading", { name: "pdf-tools 1.0.0" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Skill metadata" }).getByText("Split, merge and fill PDF forms.")).toBeVisible();
  await page.goto("/packages/maven/org.acme%3Ademo/1.2.0");
  await page.getByRole("tab", { name: "Builds" }).click();
  await expect(page.getByRole("link", { name: "Open CI run of arsenal-backend #42" })).toHaveAttribute(
    "href",
    "https://ci.example.test/arsenal-backend/runs/42",
  );
});

test("admin repositories: tabs, inactive view, delete a repository @smoke", async ({ page }) => {
  await page.goto("/admin/repositories");
  const list = page.getByRole("region", { name: "Repositories" });
  await expect(list.getByRole("link", { name: "libs-federated" })).toBeVisible();
  await page.getByRole("tab", { name: "Inactive" }).click();
  await expect(list.getByText("Sync paused")).toBeVisible();
  await page.getByRole("tab", { name: "Local" }).click();
  await page.getByRole("button", { name: "Actions for helm-local" }).click();
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Deleted helm-local." })).toBeVisible();
  await expect(list.getByRole("link", { name: "helm-local" })).toHaveCount(0);
});

test("repository editor: create a remote repository, then edit and save it @smoke", async ({ page }) => {
  await page.goto("/admin/repositories");
  await page.getByRole("button", { name: "New repository" }).click();
  await page.getByRole("menuitem", { name: "Remote repository" }).click();
  await page.getByRole("radio", { name: "npm" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("textbox", { name: "Repository key" }).fill("npm-upstream");
  await expect(page.getByText("The key is free.")).toBeVisible();
  await page.getByRole("textbox", { name: "URL" }).fill("https://registry.example.test");
  await page.getByRole("button", { name: "Test connection" }).click();
  await expect(page.getByText("Connection successful.")).toBeVisible();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Create repository" }).click();
  await expect(page.getByText("Repository npm-upstream created.")).toBeVisible();
  await page.getByRole("tab", { name: "Advanced" }).click();
  await page.getByRole("switch", { name: "Fail on network errors" }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Changes to npm-upstream saved.")).toBeVisible();
  await expect(page).toHaveURL(/\/admin\/repositories\/remote\/npm-upstream\/edit\?tab=advanced$/);
});

test("virtual repository: create with ordered members and a deployment target, then reorder by dragging @smoke", async ({ page }) => {
  await page.goto("/admin/repositories");
  await page.getByRole("button", { name: "New repository" }).click();
  await page.getByRole("menuitem", { name: "Virtual repository" }).click();
  await page.getByRole("radio", { name: "Docker / OCI" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("textbox", { name: "Repository key" }).fill("docker-all");
  await expect(page.getByText("The key is free.")).toBeVisible();
  await page.getByRole("button", { name: "Add docker-local" }).click();
  await page.getByRole("button", { name: "Add docker-virtual" }).click();
  await page.getByRole("combobox", { name: "Default deployment repository" }).selectOption("docker-local");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Create repository" }).click();
  await expect(page.getByText("Repository docker-all created.")).toBeVisible();
  await expect(page.getByRole("tab", { name: "Replications" })).toHaveCount(0);
  await page.getByRole("group", { name: "docker-virtual, position 2 of 2" }).dragTo(page.getByRole("group", { name: "docker-local, position 1 of 2" }));
  await expect(page.getByRole("group", { name: "docker-virtual, position 1 of 2" })).toBeVisible();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Changes to docker-all saved.")).toBeVisible();
});

test("quick repository setup: local, remote and virtual for two package types @smoke", async ({ page }) => {
  await page.goto("/admin/repositories");
  await page.getByRole("button", { name: "New repository" }).click();
  await page.getByRole("menuitem", { name: /Quick setup/ }).click();
  const types = page.getByRole("group", { name: "Package types" });
  await types.getByRole("switch", { name: "npm", exact: true }).click();
  await types.getByRole("switch", { name: "Go", exact: true }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("textbox", { name: "Name prefix" }).fill("team");
  await expect(page.getByRole("list", { name: "Repositories to create" }).getByText("Free")).toHaveCount(6);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Create repositories" }).click();
  await expect(page.getByText("6 of 6 repositories created.")).toBeVisible();
  await page.getByRole("link", { name: "Open team-go-virtual" }).click();
  await expect(page).toHaveURL(/\/admin\/repositories\/virtual\/team-go-virtual\/edit$/);
});

test("federated repository: add a member, resume sync, save, then the federation status @smoke", async ({ page }) => {
  await page.goto("/admin/repositories/federated/libs-federated/edit");
  await expect(page.getByRole("tab", { name: "Federation" })).toHaveAttribute("aria-selected", "true");
  await page.getByRole("button", { name: "Add repository" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a member repository" });
  await dialog.getByRole("radio", { name: "Member URL" }).click();
  await dialog.getByRole("textbox", { name: "Repository URL" }).fill("https://us.example.test/artifactory/libs-federated");
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("group", { name: /us\.example\.test/ }).getByText("Not saved")).toBeVisible();
  await page.getByRole("group", { name: /arsenal-eu\.example\.test/ }).getByRole("switch", { name: "Sync" }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Changes to libs-federated saved.")).toBeVisible();
  await page.getByRole("button", { name: "Federation status" }).click();
  const status = page.getByRole("dialog", { name: "Federation status of libs-federated" });
  await expect(status.getByRole("cell", { name: /us\.example\.test/ })).toBeVisible();
  await status.getByRole("button", { name: "Full sync", exact: true }).click();
  await expect(status.getByText("Full sync of libs-federated started.")).toBeVisible();
});

test("federation status dashboard: filter, raise a priority, drill down and replay a failure @smoke", async ({ page }) => {
  await page.goto("/admin/monitoring");
  await expect(page).toHaveURL(/\/admin\/monitoring\/federation$/);
  await expect(page.getByText("2 mirrors are unavailable")).toBeVisible();
  await page.getByRole("region", { name: "Federated repositories per state" }).getByRole("button", { name: /Failing/ }).click();
  await expect(page).toHaveURL(/status=failing/);
  await page.getByRole("button", { name: "High priority for npm-federated" }).click();
  await expect(page.getByText("Priority of npm-federated set to High.")).toBeVisible();
  await page.getByRole("link", { name: "npm-federated" }).click();
  await expect(page.getByRole("heading", { name: "Federation connections of npm-federated" })).toBeVisible();
  await page.getByRole("button", { name: "Replay left-pad/-/left-pad-1.3.0.tgz" }).click();
  await expect(page.getByText("1 failed binary tasks queued again.")).toBeVisible();
});

test("replication: add a push target, change the schedule, run now, then block push replications @smoke", async ({ page }) => {
  await page.goto("/admin/repositories/local/libs-release-local/edit?tab=replications");
  await expect(page.getByText("Every day at 02:00", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Add target" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a replication target" });
  await dialog.getByRole("textbox", { name: "Target repository URL" }).fill("https://eu.example.test/artifactory/libs-release-local");
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByText("Replication target https://eu.example.test/artifactory/libs-release-local added.")).toBeVisible();
  await page.getByRole("textbox", { name: "Cron expression" }).fill("0 0/30 * * * ?");
  await expect(page.getByText("Every 30 minute(s)", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Save schedule" }).click();
  await expect(page.getByText("Schedule of libs-release-local saved.")).toBeVisible();
  await page.getByRole("button", { name: "Run now" }).click();
  await expect(page.getByText("Replication of libs-release-local started.")).toBeVisible();
  // Through the sidebar, so the mock keeps the added target (a reload would reset it).
  await page.getByRole("button", { name: "Replications" }).click();
  await expect(page.getByRole("heading", { name: "Replications", level: 1 })).toBeVisible();
  await expect(page.getByText("5 of 5")).toBeVisible();
  await page.getByRole("group", { name: "Push replications" }).getByRole("button", { name: "Block push replications" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Block push replications" }).click();
  await expect(page.getByText("Push replications blocked.")).toBeVisible();
});

test("settings: test and create a layout, edit a property set, save package switches @smoke", async ({ page }) => {
  await page.goto("/admin/settings");
  await page.getByRole("link", { name: "Repository layouts" }).click();
  await expect(page.getByRole("heading", { name: "Repository layouts", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "Duplicate layout maven-2-default" }).click();
  const dialog = page.getByRole("dialog", { name: "Duplicate maven-2-default" });
  await dialog.getByRole("textbox", { name: "Path in the repository" }).fill("org/example/app/1.0-SNAPSHOT/app-1.0-20260101.120000-3.jar");
  await dialog.getByRole("button", { name: "Test" }).click();
  await expect(dialog.getByText("The path matches the artifact pattern")).toBeVisible();
  await dialog.getByRole("button", { name: "Create layout" }).click();
  await expect(page.getByText("Layout maven-2-default-copy created.")).toBeVisible();

  // Through the sidebar and the overview, so the mock keeps its state (a reload would reset it).
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("link", { name: "Property sets" }).click();
  await page.getByRole("link", { name: "Edit property set release" }).click();
  await page.getByRole("button", { name: "Remove property channel" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Property set release saved.")).toBeVisible();

  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("link", { name: "Package settings" }).click();
  await page.getByRole("switch", { name: "Weak dependency tags" }).click();
  await page.getByRole("button", { name: "Save package switches" }).click();
  await expect(page.getByText("Package switches saved.")).toBeVisible();
});

test("import and export: export a repository and import a folder @smoke", async ({ page }) => {
  await page.goto("/admin/import-export");
  await expect(page.getByRole("heading", { name: "Repository import and export", level: 1 })).toBeVisible();
  const exportForm = page.getByRole("form", { name: "Export a repository" });
  await exportForm.getByRole("combobox", { name: "Repository" }).click();
  await page.getByRole("option", { name: /^libs-release-local/ }).click();
  await exportForm.getByRole("textbox", { name: "Export to folder" }).fill("/data/export");
  await exportForm.getByRole("button", { name: "Export" }).click();
  await expect(page.getByText("libs-release-local exported to /data/export/libs-release-local.")).toBeVisible();

  await page.getByRole("tab", { name: "Import" }).click();
  const importForm = page.getByRole("form", { name: "Import into repositories" });
  await importForm.getByRole("textbox", { name: "Import from folder" }).fill("/data/export");
  await importForm.getByRole("button", { name: "Import" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("/data/export imported into All repositories.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Imports and exports on the server" }).getByText("Import of /data/export into all repositories")).toBeVisible();
});

test("artifact search: results with size, repository filter and open in the tree @smoke", async ({ page }) => {
  await page.goto("/search?type=artifacts&q=*.jar");
  const results = page.getByRole("region", { name: "Search results" });
  await expect(results.getByRole("link", { name: "example-1.0.jar", exact: true })).toBeVisible();
  await expect(results.getByRole("link", { name: "Download example-1.0.jar" })).toHaveAttribute("download", "example-1.0.jar");
  await page.getByRole("combobox", { name: "Repository" }).click();
  await page.getByRole("option", { name: "pypi-local" }).click();
  await expect(page.getByText("Nothing matches “*.jar” in pypi-local.")).toBeVisible();
  await page.getByRole("button", { name: "Search all repositories" }).click();
  await results.getByRole("link", { name: "Open example-1.0.jar in the tree" }).click();
  await expect(page).toHaveURL(/\/artifacts\/libs-release-local\/com\/example-1\.0\.jar$/);
});

test("advanced search: property and SHA-1 criteria, chips and used-by builds @smoke", async ({ page }) => {
  await page.goto("/search?type=artifacts");
  await page.getByRole("button", { name: "Advanced search" }).click();
  const props = page.getByRole("form", { name: "Property" });
  await props.getByRole("textbox", { name: "Key of property 1" }).fill("build.name");
  await props.getByRole("textbox", { name: "Value of property 1" }).fill("arsenal-backend");
  await props.getByRole("button", { name: "Search" }).click();
  await expect(page).toHaveURL(/adv=prop&p=build\.name%3Darsenal-backend$/);
  const results = page.getByRole("region", { name: "Search results" });
  await expect(results.getByRole("link", { name: "demo-1.2.0.jar", exact: true })).toBeVisible();
  await expect(page.getByRole("list", { name: "Criteria:" }).getByText("build.name = arsenal-backend")).toBeVisible();

  await page.getByRole("tab", { name: "Checksum" }).click();
  const checksum = page.getByRole("form", { name: "Checksum" });
  await checksum.getByRole("combobox", { name: "Algorithm" }).selectOption("sha1");
  await checksum.getByRole("textbox", { name: "Checksum" }).fill("8843d7f92416211de9ebb963ff4ce28125932878");
  await checksum.getByRole("button", { name: "Search" }).click();
  await expect(page.getByRole("region", { name: "Used by builds" }).getByText("arsenal-backend #42")).toBeVisible();
  await page.getByRole("button", { name: "Clear criteria" }).click();
  await expect(page.getByText("What are you looking for?")).toBeVisible();
});

test("AQL query: insert an example, run it with Ctrl+Enter, table and JSON views @smoke", async ({ page }) => {
  await page.goto("/search");
  await page.getByRole("link", { name: "AQL query" }).click();
  await page.getByRole("button", { name: "Insert example query for Items" }).click();
  await page.getByRole("textbox", { name: "Query" }).press("Control+Enter");
  await expect(page).toHaveURL(/\/search\/aql\?query=items\.find/);
  const results = page.getByRole("region", { name: "Query results" });
  await expect(results.getByRole("columnheader", { name: "name" })).toBeVisible();
  await expect(results.getByRole("cell", { name: "demo-1.2.0.jar" })).toBeVisible();
  await results.getByRole("tab", { name: "JSON" }).click();
  await expect(results.locator("pre")).toContainText('"start_pos": 0');
  await page.getByRole("textbox", { name: "Query" }).fill("items.find({repo:x})");
  await page.getByRole("button", { name: "Run", exact:true }).click();
  await expect(page.getByRole("alert")).toContainText("The query could not be run");
});

test("users: search, create a user, unlock and delete @smoke", async ({ page }) => {
  await page.goto("/admin/users");
  const list = page.getByRole("region", { name: "Users" });
  await expect(list.getByRole("button", { name: "jan.jansen", exact: true })).toBeVisible();
  await page.getByRole("textbox", { name: "Search users" }).fill("example");
  await expect(list.getByRole("button", { name: "jan.jansen", exact: true })).toBeHidden();
  await page.getByRole("textbox", { name: "Search users" }).fill("");

  await page.getByRole("button", { name: "New user", exact: true }).click();
  const sheet = page.getByRole("dialog", { name: "New user" });
  await sheet.getByRole("textbox", { name: "User name" }).fill("nina");
  await sheet.getByRole("textbox", { name: "E-mail" }).fill("nina@example.test");
  await sheet.getByLabel("Password", { exact: true }).fill("long-enough");
  await sheet.getByRole("textbox", { name: "Groups" }).fill("readers");
  await sheet.getByRole("textbox", { name: "Groups" }).press("Enter");
  await sheet.getByRole("button", { name: "Create user" }).click();
  await expect(page.getByText("User nina was created.")).toBeVisible();

  await page.getByRole("button", { name: "Actions for dev" }).click();
  await page.getByRole("menuitem", { name: "Unlock" }).click();
  await expect(page.getByText("dev was unlocked.")).toBeVisible();

  await page.getByRole("button", { name: "Actions for nina" }).click();
  await page.getByRole("menuitem", { name: "Delete", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Deleted: nina.")).toBeVisible();
});

test("groups: search, create a group with a member, edit and delete @smoke", async ({ page }) => {
  await page.goto("/admin/groups");
  const list = page.getByRole("region", { name: "Groups" });
  await expect(list.getByText("External (ldap)")).toBeVisible();
  await page.getByRole("textbox", { name: "Search groups" }).fill("build");
  await expect(list.getByRole("button", { name: "readers", exact: true })).toBeHidden();
  await page.getByRole("textbox", { name: "Search groups" }).fill("");

  await page.getByRole("button", { name: "New group", exact: true }).click();
  const sheet = page.getByRole("dialog", { name: "New group" });
  await sheet.getByRole("textbox", { name: "Group name" }).fill("qa");
  await sheet.getByRole("textbox", { name: "Members" }).fill("dev");
  await sheet.getByRole("textbox", { name: "Members" }).press("Enter");
  await sheet.getByRole("button", { name: "Create group" }).click();
  await expect(page.getByText("Group qa was created.")).toBeVisible();

  await list.getByRole("button", { name: "deployers", exact: true }).click();
  const edit = page.getByRole("dialog", { name: "Edit deployers" });
  await expect(edit.getByRole("cell", { name: "ci-deploy" })).toBeVisible();
  await edit.getByRole("textbox", { name: "Description" }).fill("Release builds");
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Group deployers was saved.")).toBeVisible();

  await page.getByRole("button", { name: "Actions for qa" }).click();
  await page.getByRole("menuitem", { name: "Delete", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Group qa was deleted.")).toBeVisible();
});

test("roles: filter by type, create a custom role, view a predefined one and delete @smoke", async ({ page }) => {
  await page.goto("/admin/roles");
  const list = page.getByRole("region", { name: "Roles" });
  await expect(list.getByRole("button", { name: "Release manager", exact: true })).toBeVisible();
  await page.getByRole("tab", { name: /Custom/ }).click();
  await expect(list.getByRole("button", { name: "Viewer", exact: true })).toBeHidden();
  await page.getByRole("tab", { name: /All/ }).click();

  await page.getByRole("button", { name: "New role", exact: true }).first().click();
  const sheet = page.getByRole("dialog", { name: "New role" });
  await sheet.getByRole("textbox", { name: "Name" }).fill("Auditor");
  await sheet.getByRole("textbox", { name: "Environments" }).fill("DEV");
  await sheet.getByRole("textbox", { name: "Environments" }).press("Enter");
  await sheet.getByRole("checkbox", { name: "Annotate on Builds" }).click();
  await sheet.getByRole("button", { name: "Create role" }).click();
  await expect(page.getByText("Role Auditor was created.")).toBeVisible();

  await list.getByRole("button", { name: "Viewer", exact: true }).click();
  const view = page.getByRole("dialog", { name: "Role Viewer" });
  await expect(view.getByRole("checkbox", { name: "Read on Builds" })).toBeDisabled();
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "Actions for Auditor" }).click();
  await page.getByRole("menuitem", { name: "Delete", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Role Auditor was deleted.")).toBeVisible();
});

test("permissions: create through the wizard, check the effective actions, edit and delete @smoke", async ({ page }) => {
  await page.goto("/admin/permissions");
  const list = page.getByRole("region", { name: "Permissions" });
  await expect(list.getByRole("link", { name: "build-publishers" })).toBeVisible();

  await page.getByRole("link", { name: "New permission", exact: true }).first().click();
  await page.getByRole("textbox", { name: "Permission name" }).fill("qa-read");
  await page.getByRole("checkbox", { name: "Any local repository" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("textbox", { name: "Users" }).fill("dev");
  await page.getByRole("textbox", { name: "Users" }).press("Enter");
  await page.getByRole("checkbox", { name: "Deploy/Cache on Repositories for dev" }).click();
  await expect(page.getByRole("checkbox", { name: "Annotate on Repositories for dev" })).toBeChecked();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("region", { name: "Effective actions" }).getByText("Deploy/Cache")).toBeVisible();
  await page.getByRole("button", { name: "Create permission" }).click();
  await expect(page.getByText("Permission qa-read was created.")).toBeVisible();

  await list.getByRole("link", { name: "acme-deployers" }).click();
  await page.getByRole("switch", { name: "Include Builds" }).click();
  await page.getByRole("navigation", { name: "Permission steps" }).getByRole("button", { name: /Review/ }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Permission acme-deployers was saved.")).toBeVisible();

  await page.getByRole("button", { name: "Actions for qa-read" }).click();
  await page.getByRole("menuitem", { name: "Delete", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Permission qa-read was deleted.")).toBeVisible();
});

test("access tokens: generate a token shown once and revoke one @smoke", async ({ page }) => {
  await page.goto("/admin/tokens");
  const list = page.getByRole("region", { name: "Access tokens" });
  await expect(list.getByText("tok-1")).toBeVisible();

  await page.getByRole("button", { name: "Generate token" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Generate token" });
  await dialog.getByRole("textbox", { name: "Description" }).fill("qa token");
  await dialog.getByRole("textbox", { name: "User name" }).fill("dev");
  await dialog.getByRole("button", { name: "Generate", exact: true }).click();
  await expect(dialog.getByRole("textbox", { name: "Access token" })).toHaveValue(/mock-token-/);
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(list.getByText("qa token")).toBeVisible();

  await list.getByRole("button", { name: "Revoke token tok-1" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Revoke", exact: true }).click();
  await expect(page.getByText("Revoked tok-1.")).toBeVisible();
});

test("profile: change the password, generate an identity token and revoke it @smoke", async ({ page }) => {
  await page.goto("/profile");
  await expect(page.getByRole("heading", { level: 1, name: "Profile" })).toBeVisible();

  const form = page.getByRole("form", { name: "Change password" });
  await form.getByLabel("Current password").fill("password");
  await form.getByLabel("New password", { exact: true }).fill("secret-123");
  await form.getByLabel("Repeat new password").fill("secret-123");
  await form.getByRole("button", { name: "Change password" }).click();
  await expect(page.getByText("Your password was changed.")).toBeVisible();

  await page.getByRole("button", { name: "Generate an identity token" }).click();
  const dialog = page.getByRole("dialog", { name: "Generate an identity token" });
  await dialog.getByLabel("Description (optional)").fill("laptop");
  await dialog.getByRole("button", { name: "Generate", exact: true }).click();
  await expect(dialog.getByRole("textbox", { name: "Access token" })).toHaveValue("mock-token");
  await dialog.getByRole("button", { name: "Done" }).click();
  const list = page.getByRole("region", { name: "Your identity tokens" });
  await expect(list.getByText("laptop")).toBeVisible();

  await list.getByRole("button", { name: "Revoke token tok-1" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Revoke", exact: true }).click();
  await expect(page.getByText("Revoked tok-1.")).toBeVisible();
});

test("security settings: read the switches, save the password and expiration policies @smoke", async ({ page }) => {
  await page.goto("/admin/settings");
  await page.getByRole("link", { name: "Security settings" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Security settings" })).toBeVisible();
  await expect(page.getByRole("region", { name: "General" }).getByText("Supported")).toBeVisible();

  const policy = page.getByRole("form", { name: "Password policy" });
  await policy.getByLabel("Minimum length").fill("12");
  await policy.getByRole("button", { name: "Save password policy" }).click();
  await expect(page.getByText("The password policy was saved.")).toBeVisible();

  const expiry = page.getByRole("form", { name: "Password expiration" });
  await expiry.getByLabel("Expire after (days)").fill("30");
  await expiry.getByRole("button", { name: "Save expiration policy" }).click();
  await expect(page.getByText("The expiration policy was saved.")).toBeVisible();
  await expect(page.getByRole("region", { name: "User lock policy" }).getByText("5", { exact: true })).toBeVisible();
});

test("projects: list, dashboard, create, then a project's storage @smoke", async ({ page }) => {
  await page.goto("/admin/projects");
  await expect(page.getByRole("heading", { level: 1, name: "Projects" })).toBeVisible();
  const list = page.getByRole("region", { name: "Projects" });
  await expect(list.getByRole("link", { name: "Alpha" })).toBeVisible();

  await page.getByRole("radio", { name: "Dashboard" }).click();
  await expect(page.getByRole("group", { name: "Alpha" }).getByText("Over quota")).toBeVisible();

  await page.getByRole("button", { name: "Create new" }).click();
  const dialog = page.getByRole("dialog", { name: "Create a project" });
  await dialog.getByLabel("Name").fill("Delta");
  await expect(dialog.getByLabel("Project key")).toHaveValue("delta");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Created project Delta.")).toBeVisible();

  await page.getByRole("group", { name: "Alpha" }).getByRole("link", { name: "Alpha" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Alpha" })).toBeVisible();
  await page.getByRole("tab", { name: "Storage" }).click();
  await expect(page.getByRole("region", { name: "Project repositories" }).getByRole("link", { name: "libs-release-local" })).toBeVisible();
});

test("project members and roles: add a member, edit roles, create a project role @smoke", async ({ page }) => {
  await page.goto("/admin/projects/alpha");
  await page.getByRole("tab", { name: "Members" }).click();
  await expect(page).toHaveURL(/\/admin\/projects\/alpha\/members$/);
  const members = page.getByRole("region", { name: "Project members" });
  await expect(members.getByText("readers")).toBeVisible();

  await page.getByRole("button", { name: "Add members" }).click();
  const dialog = page.getByRole("dialog", { name: "Add members" });
  await dialog.getByRole("textbox", { name: "Users" }).fill("olga");
  await dialog.getByRole("textbox", { name: "Users" }).press("Enter");
  await dialog.getByRole("checkbox", { name: /^Viewer/ }).click();
  await dialog.getByRole("button", { name: "Add to project" }).click();
  await expect(page.getByText("Members added: 1.")).toBeVisible();
  await expect(members.getByText("olga")).toBeVisible();

  await page.getByRole("button", { name: "Actions for olga" }).click();
  await page.getByRole("menuitem", { name: "Edit roles" }).click();
  const edit = page.getByRole("dialog", { name: "Roles of olga" });
  await edit.getByRole("checkbox", { name: /^QA tester/ }).click();
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Roles of olga saved.")).toBeVisible();

  await page.getByRole("tab", { name: "Roles" }).click();
  await page.getByRole("button", { name: "Create project role" }).click();
  const sheet = page.getByRole("dialog", { name: "New project role" });
  await sheet.getByRole("textbox", { name: "Name" }).fill("Deployer");
  await sheet.getByRole("textbox", { name: "Environments" }).fill("DEV");
  await sheet.getByRole("textbox", { name: "Environments" }).press("Enter");
  await sheet.getByRole("checkbox", { name: "Deploy on Repositories" }).click();
  await sheet.getByRole("button", { name: "Create role" }).click();
  await expect(page.getByRole("region", { name: "Project roles" }).getByRole("button", { name: "Deployer", exact: true })).toBeVisible();
});

test("repository assignment and sharing: assign, share through the wizard, then see it shared @smoke", async ({ page }) => {
  await page.goto("/admin/projects/unassigned");
  await page.getByRole("button", { name: "Assign docker-local to a project" }).click();
  const assign = page.getByRole("dialog", { name: "Assign docker-local to a project" });
  await assign.getByLabel("Project").selectOption("gamma");
  await assign.getByRole("button", { name: "Assign to project" }).click();
  await expect(page.getByText("Assigned docker-local to project gamma.")).toBeVisible();

  await page.goto("/admin/projects/alpha?tab=storage");
  await page.getByRole("button", { name: "Actions for libs-release-local" }).click();
  await page.getByRole("menuitem", { name: "Project sharing" }).click();
  const wizard = page.getByRole("dialog", { name: "Project sharing: libs-release-local" });
  await wizard.getByRole("radio", { name: "Read and annotate" }).click();
  await wizard.getByRole("checkbox", { name: /Gamma \(gamma\)/ }).click();
  await wizard.getByRole("button", { name: "Continue" }).click();
  await expect(wizard.getByText("Share with Gamma (gamma): Read and annotate")).toBeVisible();
  await wizard.getByRole("button", { name: "Share" }).click();
  await expect(page.getByText("Saved 2 sharing change(s) for libs-release-local.")).toBeVisible();

  await page.getByRole("tab", { name: "Shared repositories" }).click();
  await expect(page).toHaveURL(/\/admin\/projects\/alpha\/shared$/);
  await expect(page.getByRole("region", { name: "Shared repositories" }).getByRole("link", { name: "pypi-local" })).toBeVisible();
});

test("environments: create a global one, then a project environment @smoke", async ({ page }) => {
  await page.goto("/admin/environments");
  await expect(page.getByRole("region", { name: "Global environments" }).getByText("PROD", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Create environment" }).click();
  const dialog = page.getByRole("dialog", { name: "New global environment" });
  await dialog.getByRole("textbox", { name: "Name" }).fill("QA");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Environment QA was created.")).toBeVisible();

  await page.getByLabel("Show environments of").selectOption("alpha");
  await expect(page).toHaveURL(/project=alpha/);
  const own = page.getByRole("region", { name: "Environments of project alpha" });
  await expect(own.getByText("alpha-QA", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Create project environment" }).first().click();
  const create = page.getByRole("dialog", { name: "New environment for project alpha" });
  await create.getByRole("textbox", { name: "Name" }).fill("alpha-PERF");
  await create.getByRole("button", { name: "Create" }).click();
  await expect(own.getByText("alpha-PERF", { exact: true })).toBeVisible();
});

test("build run: modules, diff and promotion @smoke", async ({ page }) => {
  await page.goto("/builds/arsenal-backend/42?project=alpha");
  await expect(page.getByRole("heading", { level: 1, name: "arsenal-backend #42" })).toBeVisible();
  await page.getByRole("button", { name: "Open module org.acme:demo:1.2.0" }).click();
  await expect(page.getByRole("link", { name: "demo-1.2.0.jar" })).toBeVisible();
  await page.getByRole("tab", { name: "Diff" }).click();
  await page.getByRole("combobox", { name: "Compare with run" }).selectOption("41");
  await expect(page.getByRole("region", { name: "Artifacts" })).toContainText("2 new, 0 updated, 1 removed");
  await page.getByRole("button", { name: "Promote…" }).click();
  const dialog = page.getByRole("dialog", { name: "Promote arsenal-backend #42" });
  await dialog.getByRole("textbox", { name: "Status" }).fill("qa");
  await dialog.getByRole("textbox", { name: /Target repository/ }).fill("libs-release-local");
  await dialog.getByRole("button", { name: "Promote" }).click();
  await expect(page.getByText("Promoted to libs-release-local with status qa.")).toBeVisible();
});

test("release bundles: filter by stage, open a bundle's versions, then a version @smoke", async ({ page }) => {
  await page.goto("/release-bundles?stage=PROD");
  await expect(page.getByRole("heading", { level: 1, name: "Release bundles" })).toBeVisible();
  const list = page.getByRole("table");
  await expect(list.getByRole("link", { name: "partner-sdk", exact: true })).toBeVisible();
  await expect(list.getByRole("link", { name: "platform", exact: true })).toBeHidden();
  await list.getByRole("link", { name: "arsenal-release", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "arsenal-release" })).toBeVisible();
  await page.getByRole("textbox", { name: "Search versions" }).fill("stable");
  await expect(page.getByText("1 of 3 version(s)")).toBeVisible();
  await page.getByRole("link", { name: "1.1.0", exact: true }).click();
  await expect(page).toHaveURL(/\/release-bundles\/arsenal-release\/1\.1\.0\?project=alpha$/);
});

test("release bundles: create a version from a build run @smoke", async ({ page }) => {
  await page.goto("/builds/arsenal-backend/42?project=alpha");
  await page.getByRole("link", { name: "Create release bundle" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "New release bundle" })).toBeVisible();
  await page.getByRole("textbox", { name: "Name" }).fill("backend-release");
  await page.getByRole("textbox", { name: "Version" }).fill("1.0.0");
  await page.getByRole("combobox", { name: "Signing key" }).selectOption("release-gpg");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("checkbox", { name: "Select 42" })).toBeChecked();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("demo-1.2.0.jar")).toBeVisible();
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page).toHaveURL(/\/release-bundles\/backend-release\?project=alpha$/);
  await expect(page.getByText("Version 1.0.0 is being created; its status shows in the list below.")).toBeVisible();
});

test("release bundle version: timeline event, tag, content and rollback @smoke", async ({ page }) => {
  await page.goto("/release-bundles/arsenal-release/1.2.0?project=alpha");
  await expect(page.getByRole("heading", { level: 1, name: "arsenal-release 1.2.0" })).toBeVisible();
  await page.getByRole("button", { name: /^Promoted to QA/ }).click();
  await expect(page.getByRole("complementary", { name: "Promoted to QA" }).getByText("no-critical-findings")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Edit tag" }).click();
  await page.getByRole("textbox", { name: "Tag" }).fill("rc-1");
  await page.getByRole("button", { name: "Save tag" }).click();
  await expect(page.getByText("Tag set to rc-1.")).toBeVisible();
  await page.getByRole("tab", { name: "Content", exact: true }).click();
  await expect(page.getByRole("link", { name: "Build arsenal-ci #42" }).first()).toBeVisible();
  await page.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menuitem", { name: "Roll back from QA…" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Roll back" }).click();
  await expect(page.getByText("Version 1.2.0 was rolled back from QA.")).toBeVisible();
});

test("release bundle stages board: promote a version @smoke", async ({ page }) => {
  await page.goto("/release-bundles/arsenal-release?project=alpha&tab=stages");
  const board = page.getByRole("group", { name: "Stages board" });
  await expect(board.getByRole("region", { name: "QA" })).toBeVisible();
  await board.getByRole("region", { name: "QA" }).getByRole("button", { name: /^1\.2\.0/ }).click();
  await page.getByRole("region", { name: "Selected version" }).getByRole("button", { name: "Promote…" }).click();
  const dialog = page.getByRole("dialog", { name: "Promote arsenal-release 1.2.0" });
  await expect(dialog.getByRole("combobox", { name: "Target stage" })).toHaveValue("alpha-UAT");
  await dialog.getByRole("button", { name: "Promote" }).click();
  await expect(dialog.getByText("Version 1.2.0 was promoted to alpha-UAT.")).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(board.getByRole("region", { name: "alpha-UAT" }).getByRole("button", { name: /^1\.2\.0/ })).toBeVisible();
});

test("release bundle export: export a version, then delete the archive @smoke", async ({ page }) => {
  await page.goto("/release-bundles/arsenal-release/1.2.0?project=alpha");
  await expect(page.getByRole("heading", { level: 1, name: "arsenal-release 1.2.0" })).toBeVisible();
  await page.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menuitem", { name: "Export…" }).click();
  const dialog = page.getByRole("dialog", { name: "Export arsenal-release 1.2.0" });
  await dialog.getByRole("button", { name: "Export", exact: true }).click();
  await expect(dialog.getByRole("link", { name: "Download archive" })).toBeVisible({ timeout: 10_000 });
  await dialog.getByRole("button", { name: "Delete archive…" }).click();
  await dialog.getByRole("button", { name: "Delete archive", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Export", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: /^Exported \(archive deleted\)/ })).toBeVisible();
});

test("stages and lifecycle: create a stage, attach it to the lifecycle and save @smoke", async ({ page }) => {
  await page.goto("/admin/lifecycle");
  await expect(page.getByRole("heading", { level: 2, name: "Global lifecycle" })).toBeVisible();
  await page.getByRole("button", { name: "Create stage" }).first().click();
  const dialog = page.getByRole("dialog", { name: "New global stage" });
  await dialog.getByRole("textbox", { name: "Name" }).fill("STAGING");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Stage STAGING was created.")).toBeVisible();

  await page.getByRole("button", { name: "Edit lifecycle" }).click();
  await page.getByRole("combobox", { name: "Stage to attach" }).selectOption("STAGING");
  await page.getByRole("button", { name: "Attach", exact: true }).click();
  await page.getByRole("button", { name: "Move STAGING up" }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("The lifecycle was saved.")).toBeVisible();
  const order = page.getByRole("list", { name: "Stages in order" }).getByRole("listitem");
  await expect(order).toHaveText([/DEV/, /STAGING/, /QA/, /PROD/]);
});

test("evidence: view a release bundle's evidence, then delete one @smoke", async ({ page }) => {
  await page.goto("/release-bundles/arsenal-release/1.2.0?project=alpha&tab=evidence");
  const evidence = page.getByRole("region", { name: "Evidence" });
  await expect(evidence.getByRole("row")).toHaveCount(5);
  await evidence.getByRole("button", { name: /^View provenance/ }).click();
  const drawer = page.getByRole("complementary", { name: "Evidence provenance" });
  await expect(drawer.getByText(/runDetails/)).toBeVisible();
  await drawer.getByRole("tab", { name: "Spec" }).click();
  await expect(drawer.getByText(/in-toto\.io\/Statement\/v1/)).toBeVisible();
  await drawer.getByRole("button", { name: "Delete evidence" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete evidence" }).click();
  await expect(page.getByText("Evidence provenance deleted.")).toBeVisible();
  await expect(evidence.getByRole("row")).toHaveCount(4);
});

test("general settings: change the server name and trash retention, then save @smoke", async ({ page }) => {
  await page.goto("/admin/settings/general");
  const name = page.getByLabel("Server name");
  await expect(name).toHaveValue("arsenal-eu-1");
  await name.fill("arsenal-eu-2");
  await page.getByLabel("Keep items for (days)").fill("30");
  await expect(page.getByText("Unsaved changes")).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("General settings saved.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
});

test("proxies: create a proxy, then delete it; a proxy in use cannot be deleted @smoke", async ({ page }) => {
  await page.goto("/admin/settings/proxies");
  await page.getByRole("button", { name: "New proxy" }).first().click();
  const form = page.getByRole("form", { name: "Proxy" });
  await form.getByLabel("Key", { exact: true }).fill("dmz-proxy");
  await form.getByLabel("Host", { exact: true }).fill("dmz.example.test");
  await form.getByLabel("Port", { exact: true }).fill("3129");
  await form.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Proxy dmz-proxy created.")).toBeVisible();
  await page.getByRole("button", { name: "Delete proxy corp-proxy" }).click();
  await expect(page.getByRole("alertdialog").getByText(/cannot be deleted while repositories use it/)).toBeVisible();
  await page.getByRole("alertdialog").getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: "Delete proxy dmz-proxy" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByText("Proxy dmz-proxy deleted.")).toBeVisible();
});

test("keys: add a certificate, then delete it; add an RSA key pair after verifying it @smoke", async ({ page }) => {
  await page.goto("/admin/security/keys?tab=certificates");
  await page.getByRole("button", { name: "Add certificate" }).first().click();
  const cert = page.getByRole("form", { name: "Add certificate" });
  await cert.getByLabel("Alias", { exact: true }).fill("mirror-client");
  await cert
    .getByLabel("Certificate and private key (PEM)", { exact: true })
    .fill("-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----");
  await cert.getByRole("button", { name: "Add certificate" }).click();
  await expect(page.getByText("Certificate mirror-client added.")).toBeVisible();
  await page.getByRole("button", { name: "Delete mirror-client" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByText("Certificate mirror-client deleted.")).toBeVisible();

  await page.getByRole("tab", { name: "Key pairs" }).click();
  await page.getByRole("button", { name: "New key pair" }).first().click();
  const pair = page.getByRole("form", { name: "New key pair" });
  await pair.getByLabel("Name", { exact: true }).fill("rpm-signing");
  await pair.getByLabel("Alias", { exact: true }).fill("rpm");
  await pair.getByLabel("Type", { exact: true }).selectOption("RSA");
  await pair.getByLabel("Public key", { exact: true }).fill("-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----");
  await pair.getByLabel("Private key", { exact: true }).fill("-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----");
  await pair.getByRole("button", { name: "Verify" }).click();
  await expect(pair.getByText("The keys belong together.")).toBeVisible();
  await pair.getByRole("button", { name: "Add key pair" }).click();
  await expect(page.getByText("Key pair rpm-signing added.")).toBeVisible();
});

test("webhooks: create a webhook after a test, then read a failed delivery @smoke", async ({ page }) => {
  await page.goto("/admin/webhooks/new");
  const form = page.getByRole("form", { name: "Webhook" });
  await form.getByLabel("Name").fill("smoke-hook");
  await form.getByLabel("Target URL").fill("https://hooks.example.test/smoke");
  await form.getByRole("checkbox", { name: "Deployed" }).click();
  await form.getByRole("switch", { name: "Any local repository" }).click();
  await form.getByRole("button", { name: "Test" }).click();
  await expect(page.getByText("The test payload was delivered (HTTP 200).")).toBeVisible();
  await form.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Webhook smoke-hook was created.")).toBeVisible();
  await expect(page.getByRole("link", { name: "smoke-hook", exact: true })).toBeVisible();

  await page.getByRole("tab", { name: "Troubleshooting" }).click();
  const log = page.getByRole("region", { name: "Troubleshooting" });
  await log.getByRole("button", { name: /All events\s+of deploy-notify/ }).click();
  await log.getByRole("button", { name: /View deleted event of/ }).click();
  const drawer = page.getByRole("complementary", { name: "deploy-notify: deleted" });
  await expect(drawer.getByText("Receiver answered 502 Bad Gateway")).toBeVisible();
  await drawer.getByRole("tab", { name: "Response" }).click();
  await expect(drawer.getByText("Bad gateway")).toBeVisible();
});

test("mail: change the host, save, then send a test mail @smoke", async ({ page }) => {
  await page.goto("/admin/settings/mail");
  const form = page.getByRole("form", { name: "Mail server" });
  await form.getByLabel("Host", { exact: true }).fill("mail.example.test");
  await expect(page.getByRole("button", { name: "Send test mail" })).toBeDisabled();
  await form.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Mail server settings saved.")).toBeVisible();
  await page.getByLabel("Recipient").fill("ops@example.test");
  await page.getByRole("button", { name: "Send test mail" }).click();
  await expect(page.getByRole("note")).toHaveText("Test email sent to ops@example.test");
});

test("logs and support bundles: tail a log, create and delete a bundle @smoke", async ({ page }) => {
  await page.goto("/admin/monitoring/logs");
  await expect(page.getByRole("region", { name: "Content of arsenal-service.log" })).toContainText("Disk usage above 80%");
  await page.getByLabel("Log file").selectOption("arsenal-access.log");
  await expect(page.getByRole("region", { name: "Content of arsenal-access.log" })).toContainText("DOWNLOAD libs-release-local");
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByText(/Paused, last read/)).toBeVisible();

  await page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "Support bundles" }).click();
  await expect(page).toHaveURL(/\/admin\/monitoring\/support/);
  await page.getByRole("button", { name: "New support bundle" }).click();
  const dialog = page.getByRole("dialog", { name: "New support bundle" });
  await dialog.getByLabel("Name").fill("smoke-bundle");
  await dialog.getByRole("button", { name: "Create bundle" }).click();
  await expect(page.getByText("Support bundle smoke-bundle created.")).toBeVisible();
  await page.getByRole("button", { name: "Delete smoke-bundle" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Support bundle smoke-bundle deleted.")).toBeVisible();
});

test("service status and storage: see an unhealthy service, recalculate storage @smoke", async ({ page }) => {
  await page.goto("/admin/monitoring/services");
  await expect(page.getByRole("group", { name: "Platform status" })).toContainText("3 of 5");
  await expect(page.getByRole("table")).toContainText("Database connection refused");
  await page.getByPlaceholder("Filter by service, node or URL").fill("node-b");
  await expect(page).toHaveURL(/q=node-b/);

  await page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "Storage" }).click();
  await expect(page).toHaveURL(/\/admin\/monitoring\/storage/);
  await expect(page.getByRole("link", { name: "libs-release-local" })).toBeVisible();
  await page.getByRole("button", { name: "Recalculate" }).click();
  await expect(page.getByText(/Recalculation started/)).toBeVisible();
});

test("maintenance, backups and system export: save a schedule, create a backup, export the system @smoke", async ({ page }) => {
  await page.goto("/admin/maintenance");
  const form = page.getByRole("form", { name: "Maintenance schedules and quota" });
  await form.getByLabel("Warning (%)").fill("80");
  await form.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Maintenance settings saved.")).toBeVisible();
  await page.getByRole("button", { name: "Run garbage collection now" }).click();
  await expect(page.getByText("Garbage collection started", { exact: true })).toBeVisible();

  await page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "Backups" }).click();
  await expect(page).toHaveURL(/\/admin\/backups/);
  await page.getByRole("button", { name: "New backup" }).click();
  const dialog = page.getByRole("dialog", { name: "New backup" });
  await dialog.getByLabel("Key").fill("smoke-backup");
  await dialog.getByLabel("Folder on the server").fill("/data/backups");
  await dialog.getByRole("button", { name: "Create backup" }).click();
  await expect(page.getByText("Backup smoke-backup created.")).toBeVisible();

  await page.getByRole("navigation", { name: "Section navigation" }).getByRole("button", { name: "System import & export" }).click();
  await expect(page).toHaveURL(/\/admin\/import-export\/system/);
  await page.getByLabel("Export to folder").fill("/data/export");
  await page.getByRole("button", { name: "Export system" }).click();
  await expect(page.getByText("System exported to /data/export.")).toBeVisible();
});

test("cleanup policies: create a policy, dry run it and read the run summary @smoke", async ({ page }) => {
  await page.goto("/admin/cleanup");
  await page.getByRole("button", { name: "Create policy" }).click();
  await page.getByRole("menuitem", { name: "Builds" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "New cleanup policy: Builds" })).toBeVisible();
  await page.getByLabel("Key", { exact: true }).fill("smoke-builds");
  await page.getByRole("button", { name: /Continue/ }).click();
  await page.getByRole("button", { name: /Continue/ }).click();
  await page.getByRole("button", { name: /Continue/ }).click();
  await page.getByRole("button", { name: /Create policy/ }).click();
  await expect(page.getByText("Policy smoke-builds saved.")).toBeVisible();

  await page.getByRole("button", { name: "Dry run of smoke-builds" }).click();
  await expect(page.getByText(/Dry run of smoke-builds started/)).toBeVisible();
  await page.getByRole("tab", { name: "Runs" }).click();
  await expect(page).toHaveURL(/tab=runs/);
  await page.getByRole("button", { name: "Summary of run run-2" }).click();
  await expect(page.getByRole("dialog", { name: "Run of old-snapshots" })).toBeVisible();
});
