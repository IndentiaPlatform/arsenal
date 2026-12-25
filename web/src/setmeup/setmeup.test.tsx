import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { buildSnippets, dockerConnectorOf, familyOf, parseBaseUrl, repoSnippets, repoUrlFor, TOKEN_PLACEHOLDER, type RepoSetup } from "./model";

const BASE = "https://arsenal.example.test";
const setup = (over: Partial<RepoSetup>): RepoSetup => ({
  baseUrl: BASE,
  repo: "r",
  packageType: "generic",
  rclass: "local",
  repoUrl: `${BASE}/artifactory/r`,
  user: "dev",
  ...over,
});
const codes = (tab: { snippets: { code: string }[] }) => tab.snippets.map((s) => s.code).join("\n");

describe("set me up model", () => {
  it("reads the base URL and the federated member URL", () => {
    expect(parseBaseUrl("<config><urlBase> https://a.test/ </urlBase></config>")).toBe("https://a.test");
    expect(parseBaseUrl("<config><urlBase></urlBase></config>")).toBeUndefined();
    expect(parseBaseUrl("<config><urlBase>javascript:alert(1)</urlBase></config>")).toBeUndefined();
    expect(parseBaseUrl(undefined)).toBeUndefined();
    const members = [
      { url: "https://other.test/artifactory/f", enabled: true },
      { url: `${BASE}/artifactory/f/`, enabled: true },
    ];
    expect(repoUrlFor({ key: "f", rclass: "federated", members }, BASE)).toBe(`${BASE}/artifactory/f`);
    expect(repoUrlFor({ key: "f", rclass: "federated", members: [members[0]] }, BASE)).toBe(`${BASE}/artifactory/f`);
    expect(repoUrlFor({ key: "l", rclass: "local" }, BASE)).toBe(`${BASE}/artifactory/l`);
  });

  it("maps package types to snippet families", () => {
    expect(familyOf("Gradle")).toBe("maven");
    expect(familyOf("OCI")).toBe("docker");
    expect(familyOf("agentplugins")).toBe("agentplugins");
    expect(familyOf("debian")).toBe("generic");
  });

  it("writes snippets per package type with the token or a placeholder", () => {
    const mvn = repoSnippets(setup({ packageType: "maven" }));
    expect(codes(mvn.configure)).toContain(`<password>${TOKEN_PLACEHOLDER}</password>`);
    expect(codes(mvn.configure)).toContain(`jf c add arsenal --url=${BASE} --user=dev`);
    expect(codes(mvn.resolve)).toContain(`<url>${BASE}/artifactory/r</url>`);
    const npm = repoSnippets(setup({ packageType: "npm", token: "T1", npmAuth: "_auth = ZGV2Ong=\n" }));
    expect(codes(npm.configure)).toContain(`registry=${BASE}/artifactory/api/npm/r/\n//arsenal.example.test/artifactory/api/npm/r/:_authToken=T1`);
    expect(codes(npm.configure)).toContain("_auth = ZGV2Ong=");
    expect(codes(repoSnippets(setup({ packageType: "pypi", token: "T" })).configure)).toContain(
      `index-url = https://dev:T@arsenal.example.test/artifactory/api/pypi/r/simple`,
    );
    expect(codes(repoSnippets(setup({ packageType: "docker" })).deploy)).toContain("docker push arsenal.example.test/r/<image>:<tag>");
    // A repository with its own connector port is named by host:port, without the repository path.
    const connector = repoSnippets(setup({ packageType: "docker", dockerConnector: { port: 5000, host: "10.0.0.5" } }));
    expect(codes(connector.configure)).toContain("docker login 10.0.0.5:5000 --username dev");
    expect(codes(connector.configure)).toContain('"insecure-registries": ["10.0.0.5:5000"]');
    expect(codes(connector.resolve)).toContain("docker pull 10.0.0.5:5000/<image>:<tag>");
    expect(codes(connector.deploy)).toContain("docker push 10.0.0.5:5000/<image>:<tag>");
    expect(dockerConnectorOf({ dockerConnector: { port: 70000 } })).toBeUndefined();
    expect(dockerConnectorOf({ dockerConnector: { port: 5000, host: " " } })).toEqual({ port: 5000, host: null, pathEnabled: false });
    expect(dockerConnectorOf(undefined)).toBeUndefined();
    expect(codes(repoSnippets(setup({ packageType: "cargo", token: "T" })).configure)).toContain('token = "Bearer T"');
    expect(codes(repoSnippets(setup({ packageType: "go" })).configure)).toContain("/artifactory/api/go/r,direct");
    expect(codes(repoSnippets(setup({ packageType: "nuget" })).configure)).toContain("/artifactory/api/nuget/v3/r/index.json");
    expect(codes(repoSnippets(setup({ packageType: "helm" })).configure)).toContain("helm repo add r");
    expect(codes(repoSnippets(setup({ packageType: "terraform" })).configure)).toContain('credentials "arsenal.example.test"');
    expect(codes(repoSnippets(setup({ packageType: "agentplugins", token: "T" })).configure)).toContain('"Authorization": "Bearer T"');
    expect(codes(repoSnippets(setup({})).deploy)).toContain(`-T <file> "${BASE}/artifactory/r/<path>/<file>"`);
  });

  it("follows the repository class for deploy", () => {
    expect(repoSnippets(setup({ rclass: "remote" })).deploy.gap).toBe("remoteNoDeploy");
    expect(repoSnippets(setup({ rclass: "virtual" })).deploy.gap).toBe("virtualNoDeploy");
    const v = repoSnippets(setup({ rclass: "virtual", packageType: "maven", deployRepo: "rel" }));
    expect(codes(v.deploy)).toContain(`<url>${BASE}/artifactory/rel</url>`);
    const fed = repoSnippets(setup({ rclass: "federated", repoUrl: "https://eu.test/artifactory/r" }));
    expect(codes(fed.resolve)).toContain('"https://eu.test/artifactory/r/<path>"');
  });

  it("writes build-info upload snippets, scoped to a project", () => {
    const b = buildSnippets({ baseUrl: BASE, user: "dev", project: "alpha" });
    expect(b.resolve.gap).toBe("buildsNoResolve");
    expect(codes(b.deploy)).toContain("jf rt build-publish <build-name> <build-number> --project=alpha");
    expect(codes(b.deploy)).toContain(`"${BASE}/artifactory/api/build?project=alpha"`);
    expect(codes(buildSnippets({ baseUrl: BASE, user: "dev" }).deploy)).not.toContain("project");
  });
});

/** Activate a tab by focus (radix activates on focus; see details.test.tsx). */
async function openTab(dialog: HTMLElement, name: string) {
  const el = within(dialog).getByRole("tab", { name });
  el.focus();
  await waitFor(() => expect(el).toHaveAttribute("aria-selected", "true"));
  return within(dialog).getByRole("tabpanel");
}

async function openFromRepo(url: string) {
  const user = userEvent.setup();
  const view = renderApp(url);
  // At a repository root the button is in the browser's toolbar, in a folder in the details pane.
  const browser = await screen.findByRole("region", { name: "Repository browser" });
  await user.click((await within(browser).findAllByRole("button", { name: "Set me up" }))[0]);
  const dialog = await screen.findByRole("dialog", { name: "Set me up" });
  return { user, dialog, ...view };
}

describe("set me up wizard", () => {
  it.each([
    { both: true, login: "arsenal.example.test", prefix: "arsenal.example.test/docker-local" },
    { both: false, login: "port.example.test:5000", prefix: "port.example.test:5000" },
  ])("selects the same Docker route for login, pull, tag and push (port plus path: $both)", async ({ both, login, prefix }) => {
    server.use(http.get("*/artifactory/api/repositories/docker-local", () => HttpResponse.json({
      key: "docker-local", rclass: "local", packageType: "docker", dockerPathEnabled: both,
      dockerConnector: { port: 5000, host: "port.example.test", pathEnabled: both },
    })));
    const { dialog } = await openFromRepo("/artifacts/docker-local/");
    const command = await within(dialog).findByText(/docker login .+ --username/);
    expect(command).toHaveTextContent("docker login " + login + " --username admin --password-stdin");
    if (both) {
      expect(within(dialog).queryByText(/insecure-registries/)).toBeNull();
      expect(within(dialog).queryByText(/port.example.test/)).toBeNull();
    } else {
      expect(within(dialog).getByText(/insecure-registries/)).toHaveTextContent('"insecure-registries": ["port.example.test:5000"]');
    }
    const image = prefix + "/<image>:<tag>";
    expect(await openTab(dialog, "Resolve")).toHaveTextContent("docker pull " + image);
    const deploy = await openTab(dialog, "Deploy");
    expect(deploy).toHaveTextContent("docker tag <image>:<tag> " + image);
    expect(deploy).toHaveTextContent("docker push " + image);
  });

  it("does not give unreachable Docker commands when an imported repository has no usable address", async () => {
    server.use(http.get("*/artifactory/api/repositories/docker-local", () => HttpResponse.json({
      key: "docker-local", rclass: "local", packageType: "docker", dockerPathEnabled: false, dockerConnector: { port: 0 },
    })));
    const { dialog } = await openFromRepo("/artifacts/docker-local/");
    expect(await within(dialog).findByText("No Docker address is configured. Enable path access under Advanced.")).toBeInTheDocument();
    expect(within(dialog).queryByText(/docker login/)).toBeNull();
    expect(within(dialog).queryByRole("tab", {name: "Deploy"})).toBeNull();
  });

  it("opens from a repository with its snippets and inserts a generated token", async () => {
    let body: unknown;
    server.use(
      http.post("*/access/api/v1/tokens", async ({ request }) => {
        body = await request.json();
        return HttpResponse.json({ token_id: "tok-9", access_token: "fresh-token", expires_in: 7200 });
      }),
    );
    const { user, dialog } = await openFromRepo("/artifacts/libs-release-local/");
    expect(within(dialog).getByRole("combobox", { name: "Set up" })).toHaveValue("repo:libs-release-local");
    expect(await within(dialog).findByText(/<password><TOKEN><\/password>/)).toBeInTheDocument();

    await user.click(within(dialog).getByRole("switch", { name: "Generate a token and put it into the snippets" }));
    expect(await within(dialog).findByText(/Token tok-9 generated, valid for 2 hours/)).toBeInTheDocument();
    expect(body).toMatchObject({ description: "Set me up: libs-release-local", scope: "applied-permissions/user" });
    expect(within(dialog).getByText(/<password>fresh-token<\/password>/)).toBeInTheDocument();

    const resolve = await openTab(dialog, "Resolve");
    expect(within(resolve).getByText("Resolving needs read permission on libs-release-local.")).toBeInTheDocument();
    expect(within(resolve).getByText(/<url>https:\/\/arsenal\.example\.test\/artifactory\/libs-release-local<\/url>/)).toBeInTheDocument();
    const deploy = await openTab(dialog, "Deploy");
    expect(within(deploy).getByText("Deploying needs deploy permission on libs-release-local.")).toBeInTheDocument();
    expect(within(deploy).getByText("mvn deploy")).toBeInTheDocument();

    // Switching the token off brings the placeholder back.
    await user.click(within(dialog).getByRole("switch", { name: "Generate a token and put it into the snippets" }));
    await openTab(dialog, "Configure");
    expect(within(dialog).getByText(/<password><TOKEN><\/password>/)).toBeInTheDocument();
  });

  it("uses the local member of a federated repository", async () => {
    const { dialog } = await openFromRepo("/artifacts/libs-federated/");
    expect(
      await within(dialog).findByText("Federated repository: the snippets use this server's member, https://arsenal.example.test/artifactory/libs-federated."),
    ).toBeInTheDocument();
    const resolve = await openTab(dialog, "Resolve");
    expect(within(resolve).getByText(/"https:\/\/arsenal\.example\.test\/artifactory\/libs-federated\/<path>"/)).toBeInTheDocument();
  });

  it("offers the legacy _auth line for npm and no deploy for a remote", async () => {
    const { dialog } = await openFromRepo("/artifacts/npm-remote/");
    expect(await within(dialog).findByText(/_auth = YWRtaW46bW9jay1zZWNyZXQ=/)).toBeInTheDocument();
    const deploy = await openTab(dialog, "Deploy");
    expect(within(deploy).getByText("A remote repository caches its upstream; nothing can be deployed to it.")).toBeInTheDocument();
  });

  it("deploys through a virtual repository's default deployment repository", async () => {
    const { dialog } = await openFromRepo("/artifacts/libs-virtual/");
    await within(dialog).findByText(/settings\.xml/);
    const deploy = await openTab(dialog, "Deploy");
    expect(within(deploy).getByText("Deploying needs deploy permission on libs-release-local.")).toBeInTheDocument();
    expect(within(deploy).getAllByText(/artifactory\/libs-release-local/).length).toBeGreaterThan(0);
  });

  it("falls back to the page address when the base URL cannot be read", async () => {
    state.isAdmin = false;
    const { dialog } = await openFromRepo("/artifacts/pypi-local/");
    const origin = window.location.origin;
    expect(await within(dialog).findByText(`No base URL is configured (or you may not read it), so the snippets use this page's address, ${origin}.`)).toBeInTheDocument();
    expect(within(dialog).getByText(new RegExp(`repository = ${origin}/artifactory/api/pypi/pypi-local`))).toBeInTheDocument();
  });

  it("shows repository and token errors with a retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories/:key", ({ params }) =>
        fail && params.key === "helm-local" ? HttpResponse.json({ errors: [{ status: 500, message: "Config unavailable" }] }, { status: 500 }) : undefined,
      ),
      http.post("*/access/api/v1/tokens", () => HttpResponse.json({ errors: [{ status: 403, message: "Token creation refused" }] }, { status: 403 })),
    );
    const { user, dialog } = await openFromRepo("/artifacts/helm-local/");
    expect(await within(dialog).findByText("Config unavailable")).toBeInTheDocument();
    fail = false;
    await user.click(within(dialog).getByRole("button", { name: "Retry" }));
    expect(await within(dialog).findByText(/helm repo add helm-local/)).toBeInTheDocument();

    await user.click(within(dialog).getByRole("switch", { name: "Generate a token and put it into the snippets" }));
    expect(await within(dialog).findByText("Token creation refused")).toBeInTheDocument();
    expect(within(dialog).getByText(/--password <TOKEN>/)).toBeInTheDocument();
  });

  it("opens from the user menu, empty first, and sets up build info for the project in scope", async () => {
    const user = userEvent.setup();
    renderApp("/?project=alpha");
    await screen.findByRole("heading", { name: "Overview" });
    await user.click(await screen.findByRole("button", { name: /user menu|account|gebruikersmenu/i }));
    await user.click(await screen.findByRole("menuitem", { name: "Set me up" }));
    const dialog = await screen.findByRole("dialog", { name: "Set me up" });
    expect(within(dialog).getByText("Choose what to set up to see the snippets.")).toBeInTheDocument();

    const select = within(dialog).getByRole("combobox", { name: "Set up" });
    await within(dialog).findByRole("option", { name: "libs-release-local" });
    await user.selectOptions(select, "Build info upload (project alpha)");
    expect(within(dialog).queryByRole("tab", { name: "Resolve" })).not.toBeInTheDocument();
    const upload = await openTab(dialog, "Upload");
    expect(within(upload).getByText(/jf rt build-publish <build-name> <build-number> --project=alpha/)).toBeInTheDocument();

    await user.selectOptions(select, "docker-local");
    expect(await within(dialog).findByText(/docker login arsenal\.example\.test --username admin --password-stdin/)).toBeInTheDocument();

    await user.click(within(dialog).getAllByRole("button", { name: "Close" })[0]);
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("says when there are no repositories and loads in Dutch", async () => {
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])));
    const user = userEvent.setup();
    renderApp("/", "nl");
    await user.click(await screen.findByRole("button", { name: /user menu|account|gebruikersmenu/i }));
    await user.click(await screen.findByRole("menuitem", { name: "Instellen" }));
    const dialog = await screen.findByRole("dialog", { name: "Client instellen" });
    expect(await within(dialog).findByText("Er zijn nog geen repository's; build-info kan wel ingesteld worden.")).toBeInTheDocument();
    expect(within(dialog).getByRole("combobox", { name: "Instellen voor" })).toBeInTheDocument();
  });
});
