import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  consumersOf,
  repoKindOf,
  sharedReposOf,
  sharingCalls,
  sharingDraftOf,
  sharingProblem,
  sharingTargets,
  toggleProject,
  unassignedCounts,
  unassignedRepos,
} from "./sharing";

const fail = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });
const table = async (name: string) => within(await screen.findByRole("region", { name })).findByRole("table");
const rowOf = async (name: string, list: string) => (await within(await table(list)).findByRole("link", { name })).closest("tr") as HTMLElement;

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function chooseMenuItem(menu: string, item: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: menu });
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("sharing model", () => {
  it("reads repositories shared into a project in its shapes", () => {
    const rows = sharedReposOf(
      {
        repositories: [
          { repoKey: "z-remote", repoType: "REMOTE", packageType: "NPM", sourceProjectKey: "a", sharedDate: 0, readOnly: true, internalRemote: true },
          { key: "m-local", rclass: "local", project_key: "b", shared_at: "x", permission: "READ_ANNOTATE" },
          { repoKey: "own", projectKey: "me" },
          { repoKey: "" },
          null as never,
        ],
      },
      "me",
    );
    expect(rows).toEqual([
      { key: "m-local", type: "local", packageType: "", owner: "b", sharedAt: undefined, permission: "annotate", internalRemote: false },
      { key: "z-remote", type: "remote", packageType: "npm", owner: "a", sharedAt: "1970-01-01T00:00:00.000Z", permission: "read", internalRemote: true },
    ]);
    expect(sharedReposOf([{ repoKey: "r", sharedAt: "1700000000000", permissions: ["READ"] }], "me")[0]).toMatchObject({
      sharedAt: new Date(1700000000000).toISOString(),
      permission: "read",
    });
    expect(sharedReposOf(null, "me")).toEqual([]);
    expect(sharedReposOf({ repos: [{ repoKey: "r", read_only: false }] }, "me")[0].permission).toBe("annotate");
  });

  it("reads the projects a repository is shared with", () => {
    expect(consumersOf(["b", " a ", "b", ""])).toEqual([
      { project: "a", permission: "read" },
      { project: "b", permission: "read" },
    ]);
    expect(consumersOf({ consumers: [{ projectKey: "x", readOnly: false }, { project_key: "y", permission: "READ" }, { key: "z" }] })).toEqual([
      { project: "x", permission: "annotate" },
      { project: "y", permission: "read" },
      { project: "z", permission: "read" },
    ]);
    expect(consumersOf({ projects: [{}] })).toEqual([]);
    expect(consumersOf(undefined)).toEqual([]);
  });

  it("lists unassigned repositories by kind and leaves failed lookups out", () => {
    expect(repoKindOf("LOCAL")).toBe("local");
    expect(repoKindOf("RELEASE_BUNDLES")).toBe("releaseBundles");
    expect(repoKindOf("releasebundle")).toBe("releaseBundles");
    expect(repoKindOf("cache")).toBeUndefined();
    const base = { packageType: "", files: 0 };
    const data = {
      repos: [
        { ...base, key: "b", type: "remote" },
        { ...base, key: "a", type: "local" },
        { ...base, key: "c", type: "local", project: "p" },
        { ...base, key: "d", type: "local" },
        { ...base, key: "e", type: "release_bundles" },
      ],
      failed: ["d"],
    };
    expect(unassignedRepos(data).map((r) => r.key)).toEqual(["a", "b", "e"]);
    expect(unassignedRepos(data, "local").map((r) => r.key)).toEqual(["a"]);
    expect(unassignedCounts(data)).toEqual({ all: 3, local: 1, remote: 1, virtual: 0, federated: 0, releaseBundles: 1 });
    expect(unassignedRepos(undefined)).toEqual([]);
  });

  it("plans the share and unshare calls of a draft", () => {
    const targets = sharingTargets(["c", "owner", "a", "b"], "owner");
    expect(targets).toEqual(["a", "b", "c"]);
    const current = [
      { project: "a", permission: "read" as const },
      { project: "b", permission: "annotate" as const },
    ];
    const draft = sharingDraftOf(current, targets);
    expect(draft).toEqual({ permission: "annotate", scope: "some", projects: ["a", "b"] });
    expect(sharingDraftOf([], targets)).toEqual({ permission: "read", scope: "some", projects: [] });
    expect(sharingDraftOf([{ project: "a", permission: "read" }], ["a"]).scope).toBe("all");
    // Same projects, permission annotate: only a changes.
    expect(sharingCalls(draft, targets, current)).toEqual([{ kind: "share", project: "a", readOnly: false }]);
    // All projects, read only: a stays, b and c are shared read only.
    expect(sharingCalls({ ...draft, scope: "all", permission: "read" }, targets, current)).toEqual([
      { kind: "share", project: "b", readOnly: true },
      { kind: "share", project: "c", readOnly: true },
    ]);
    // Unticking b stops sharing with it.
    expect(sharingCalls({ ...draft, projects: toggleProject(draft.projects, "b", false) }, targets, current)).toEqual([
      { kind: "share", project: "a", readOnly: false },
      { kind: "unshare", project: "b" },
    ]);
    expect(toggleProject(["b"], "a", true)).toEqual(["a", "b"]);
    expect(sharingProblem({ permission: "read", scope: "some", projects: [] }, targets, [])).toBe("required");
    expect(sharingProblem({ permission: "read", scope: "some", projects: [] }, targets, current)).toBeUndefined();
    expect(sharingProblem({ permission: "read", scope: "all", projects: [] }, [], [])).toBe("noTargets");
  });
});

describe("unassigned repositories", () => {
  it("lists repositories without a project by type and assigns one", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/unassigned");
    const list = await table("Unassigned repositories");
    expect(within(list).getByRole("link", { name: "docker-local" })).toBeInTheDocument();
    expect(within(list).getByRole("link", { name: "npm-remote" })).toBeInTheDocument();
    expect(within(list).queryByRole("link", { name: "libs-release-local" })).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Unassigned", selected: true })).toBeInTheDocument();

    await user.click(screen.getByRole("radio", { name: /^Remote/ }));
    await waitFor(() => expect(router.state.location.search).toBe("?type=remote"));
    expect(within(await table("Unassigned repositories")).queryByRole("link", { name: "docker-local" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: /^All/ }));

    await user.click(await screen.findByRole("button", { name: "Assign docker-local to a project" }));
    const dialog = await screen.findByRole("dialog", { name: "Assign docker-local to a project" });
    await user.click(within(dialog).getByRole("button", { name: "Assign to project" }));
    expect(within(dialog).getByText("Choose a project.")).toBeInTheDocument();
    expect(within(dialog).getByLabelText("Project")).toHaveAttribute("aria-invalid", "true");
    expect(state.sharingCalls).toEqual([]);

    await user.selectOptions(within(dialog).getByLabelText("Project"), "gamma");
    await user.click(within(dialog).getByRole("button", { name: "Assign to project" }));
    expect(await screen.findByText("Assigned docker-local to project gamma.")).toBeInTheDocument();
    expect(state.sharingCalls).toEqual(["attach:docker-local:gamma"]);
    await waitFor(() => expect(within(screen.getByRole("region", { name: "Unassigned repositories" })).queryByRole("link", { name: "docker-local" })).not.toBeInTheDocument());
  });

  it("shows a refusal in the assign dialog", async () => {
    server.use(http.put("*/access/api/v1/projects/_/attach/repositories/:repo/:project", () => fail(409, "Repository is in use by a release bundle")));
    const user = userEvent.setup();
    renderApp("/admin/projects/unassigned");
    await user.click(await screen.findByRole("button", { name: "Assign npm-remote to a project" }));
    const dialog = await screen.findByRole("dialog", { name: "Assign npm-remote to a project" });
    await user.selectOptions(within(dialog).getByLabelText("Project"), "alpha");
    await user.click(within(dialog).getByRole("button", { name: "Assign to project" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Repository is in use by a release bundle");
  });

  it("says when no repository of a type is unassigned, and opens from the projects tab", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects");
    await user.click(await screen.findByRole("tab", { name: "Unassigned" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects/unassigned"));
    await user.click(await screen.findByRole("radio", { name: /^Release bundles/ }));
    expect(await screen.findByText("No unassigned repositories of type Release bundles")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Projects" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects"));
  });

  it("shows an error with retry", async () => {
    let broken = true;
    server.use(http.get("*/artifactory/api/storageinfo", () => (broken ? fail(500, "Storage summary unavailable") : undefined)));
    const user = userEvent.setup();
    renderApp("/admin/projects/unassigned");
    expect(await screen.findByText("Storage summary unavailable")).toBeInTheDocument();
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await table("Unassigned repositories")).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/projects/unassigned");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: /Assign .* to a project/ })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/projects/unassigned", "nl");
    expect(await screen.findByRole("tab", { name: "Niet toegewezen", selected: true })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "docker-local toewijzen aan een project" })).toBeInTheDocument();
  });
});

describe("project sharing", () => {
  async function openSharing(project = "alpha", repo = "libs-release-local") {
    renderApp(`/admin/projects/${project}?tab=storage`);
    await rowOf(repo, "Project repositories");
    const user = await chooseMenuItem(`Actions for ${repo}`, "Project sharing");
    const dialog = await screen.findByRole("dialog", { name: `Project sharing: ${repo}` });
    return { user, dialog };
  }

  it("shares with more projects and another permission after a review", async () => {
    const { user, dialog } = await openSharing();
    expect(within(dialog).getByText(/Owned by project alpha/)).toBeInTheDocument();
    expect(await within(dialog).findByRole("navigation", { name: "Sharing steps" })).toBeInTheDocument();
    // Now shared with beta, read only; alpha owns it so it is no target.
    expect(within(dialog).getByRole("radio", { name: "Read" })).toBeChecked();
    expect(within(dialog).getByRole("radio", { name: "Selected projects" })).toBeChecked();
    expect(within(dialog).getByRole("checkbox", { name: /Beta \(beta\)/ })).toBeChecked();
    expect(within(dialog).getByText("Shared now: Read")).toBeInTheDocument();
    expect(within(dialog).queryByRole("checkbox", { name: /Alpha/ })).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("radio", { name: "Read and annotate" }));
    await user.click(within(dialog).getByRole("checkbox", { name: /Gamma \(gamma\)/ }));
    await user.click(within(dialog).getByRole("button", { name: "Continue" }));
    const changes = within(dialog).getByRole("list", { name: "Changes" });
    expect(within(changes).getByText("Share with Beta (beta): Read and annotate")).toBeInTheDocument();
    expect(within(changes).getByText("Share with Gamma (gamma): Read and annotate")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Share" }));
    expect(await screen.findByText("Saved 2 sharing change(s) for libs-release-local.")).toBeInTheDocument();
    expect(state.sharingCalls).toEqual(["share:libs-release-local:beta:annotate", "share:libs-release-local:gamma:annotate"]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("stops sharing with an unticked project and says when nothing changed", async () => {
    const { user, dialog } = await openSharing();
    await user.click(await within(dialog).findByRole("button", { name: "Continue" }));
    expect(within(dialog).getByText("Nothing changed: the repository is already shared this way.")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Share" })).toBeDisabled();
    await user.click(within(dialog).getByRole("button", { name: "Back" }));
    await user.click(within(dialog).getByRole("checkbox", { name: /Beta \(beta\)/ }));
    await user.click(within(dialog).getByRole("button", { name: "Continue" }));
    expect(within(dialog).getByText("Stop sharing with Beta (beta)")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Share" }));
    await waitFor(() => expect(state.sharingCalls).toEqual(["unshare:libs-release-local:beta"]));
  });

  it("needs a project when the repository is shared with none, and shares with all", async () => {
    server.use(http.get("*/artifactory/api/admin/repositories/:repo/projectScopedConsumers", () => HttpResponse.json([])));
    const { user, dialog } = await openSharing();
    expect(await within(dialog).findByText("Pick at least one project.")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Continue" })).toBeDisabled();
    await user.click(within(dialog).getByRole("radio", { name: "All projects (2)" }));
    expect(within(dialog).queryByText("Pick at least one project.")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Continue" }));
    await user.click(within(dialog).getByRole("button", { name: "Share" }));
    await waitFor(() => expect(state.sharingCalls).toEqual(["share:libs-release-local:beta:read", "share:libs-release-local:gamma:read"]));
  });

  it("lists refused changes and keeps the dialog open", async () => {
    server.use(http.put("*/access/api/v1/projects/_/share/repositories/:repo/gamma", () => fail(403, "Project gamma does not accept shares")));
    const { user, dialog } = await openSharing();
    await user.click(await within(dialog).findByRole("radio", { name: "All projects (2)" }));
    await user.click(within(dialog).getByRole("button", { name: "Continue" }));
    await user.click(within(dialog).getByRole("button", { name: "Share" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("These changes were refused:");
    expect(alert).toHaveTextContent("gamma: Project gamma does not accept shares");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    // Beta was already shared read only, so nothing else needed to be sent.
    expect(state.sharingCalls).toEqual([]);
  });

  it("shows an error with retry when the current shares cannot be read", async () => {
    let broken = true;
    server.use(
      http.get("*/artifactory/api/admin/repositories/:repo/projectScopedConsumers", () => (broken ? fail(500, "Consumers unavailable") : undefined)),
    );
    const { user, dialog } = await openSharing();
    expect(await within(dialog).findByText("Consumers unavailable")).toBeInTheDocument();
    broken = false;
    await user.click(within(dialog).getByRole("button", { name: "Retry" }));
    expect(await within(dialog).findByRole("checkbox", { name: /Beta \(beta\)/ })).toBeChecked();
  });

  it("opens from the repositories page", async () => {
    renderApp("/admin/repositories");
    await screen.findByRole("link", { name: "pypi-local" });
    const user = await chooseMenuItem("Actions for pypi-local", "Project sharing");
    const dialog = await screen.findByRole("dialog", { name: "Project sharing: pypi-local" });
    expect(await within(dialog).findByRole("radio", { name: "Read and annotate" })).toBeChecked();
    expect(within(dialog).queryByRole("checkbox", { name: /Beta/ })).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("removes a repository from its project, showing a refusal first", async () => {
    let refuse = true;
    server.use(http.delete("*/access/api/v1/projects/_/attach/repositories/:repo", () => (refuse ? fail(409, "Repository is shared with other projects") : undefined)));
    renderApp("/admin/projects/alpha?tab=storage");
    await rowOf("libs-release-local", "Project repositories");
    const user = await chooseMenuItem("Actions for libs-release-local", "Remove from project");
    const confirm = await screen.findByRole("alertdialog", { name: "Remove libs-release-local from its project?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove from project" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("Repository is shared with other projects");
    refuse = false;
    await user.click(within(confirm).getByRole("button", { name: "Remove from project" }));
    expect(await screen.findByText("Removed libs-release-local from project alpha.")).toBeInTheDocument();
    expect(state.sharingCalls).toEqual(["detach:libs-release-local"]);
    expect(await screen.findByText("No repositories in this project")).toBeInTheDocument();
  });
});

describe("shared repositories", () => {
  it("lists repositories shared into the project and stops sharing one", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/beta");
    await user.click(await screen.findByRole("tab", { name: "Shared repositories" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects/beta/shared"));
    const row = await rowOf("libs-release-local", "Shared repositories");
    expect(within(row).getByRole("link", { name: "alpha" })).toBeInTheDocument();
    expect(within(row).getByText("Read")).toBeInTheDocument();
    expect(within(row).getByText("Local")).toBeInTheDocument();
    expect(within(row).getByText("No")).toBeInTheDocument();
    expect(within(row).getByText(new Date("2026-10-01T08:00:00.000Z").toLocaleString("en"))).toBeInTheDocument();

    await user.click(within(row).getByRole("button", { name: "Stop sharing libs-release-local" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Stop sharing libs-release-local?" });
    await user.click(within(confirm).getByRole("button", { name: "Stop sharing" }));
    expect(await screen.findByText("Stopped sharing libs-release-local with project beta.")).toBeInTheDocument();
    expect(state.sharingCalls).toEqual(["unshare:libs-release-local:beta"]);
    expect(await screen.findByText("No shared repositories")).toBeInTheDocument();
  });

  it("marks internal remotes and filters by search", async () => {
    server.use(
      http.get("*/artifactory/api/admin/projects/:key/connectableRepos", () =>
        HttpResponse.json([
          { repoKey: "npm-internal", repoType: "REMOTE", packageType: "npm", sourceProjectKey: "alpha", internalRemote: true, permission: "READ_ANNOTATE" },
          { repoKey: "maven-shared", repoType: "LOCAL", packageType: "maven", sourceProjectKey: "alpha" },
        ]),
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/projects/gamma/shared");
    const row = await rowOf("npm-internal", "Shared repositories");
    expect(within(row).getByText("Internal remote")).toBeInTheDocument();
    expect(within(row).getByText("Read and annotate")).toBeInTheDocument();
    expect(screen.getByText("2 shared")).toBeInTheDocument();
    await user.type(screen.getByLabelText("Search shared repositories"), "nothing-like-this");
    expect(await screen.findByText("No matching shared repositories")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await rowOf("maven-shared", "Shared repositories")).toBeInTheDocument();
  });

  it("says when nothing is shared", async () => {
    renderApp("/admin/projects/gamma/shared");
    expect(await screen.findByText("No shared repositories")).toBeInTheDocument();
  });

  it("shows an error with retry", async () => {
    let broken = true;
    server.use(http.get("*/artifactory/api/admin/projects/:key/connectableRepos", () => (broken ? fail(500, "Sharing unavailable") : undefined)));
    const user = userEvent.setup();
    renderApp("/admin/projects/beta/shared");
    expect(await screen.findByText("Sharing unavailable")).toBeInTheDocument();
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await rowOf("libs-release-local", "Shared repositories")).toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/projects/beta/shared", "nl");
    expect(await screen.findByRole("tab", { name: "Gedeelde repositories", selected: true })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Stoppen met delen van libs-release-local" })).toBeInTheDocument();
  });
});
