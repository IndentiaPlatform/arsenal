import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { matrixParams } from "../../api";
import { state } from "../../mocks/handlers";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import {
  acceptFor,
  archiveFolder,
  deployPath,
  digestHex,
  draftProperties,
  extensionOf,
  guessGav,
  mavenPath,
  packageLayout,
  wantsPom,
} from "./model";

const DROP = "Drop files here or click to choose files to deploy";

/**
 * Files for upload tests are Node `File`s: msw's XMLHttpRequest interceptor
 * hands the body to undici, which reads Node blobs but turns a jsdom `File`
 * into the text "[object File]".
 */
const NODE_BUFFER: string = "node:buffer"; // a plain string: the app tsconfig has no Node types
const { File: NodeFile } = (await import(/* @vite-ignore */ NODE_BUFFER)) as { File: typeof File };
const file = (parts: (string | Uint8Array)[], name: string, type?: string) => new NodeFile(parts as BlobPart[], name, { type });
const GAV = { groupId: "org.acme", artifactId: "", version: "", classifier: "" };

describe("deploy model", () => {
  it("builds Maven paths from coordinates, guessing blanks from the file name", () => {
    expect(guessGav("demo-1.2.0.jar")).toEqual({ artifactId: "demo", version: "1.2.0", classifier: "" });
    expect(guessGav("my-lib-2.0-SNAPSHOT-sources.jar")).toEqual({ artifactId: "my-lib", version: "2.0-SNAPSHOT", classifier: "sources" });
    expect(guessGav("README")).toBeUndefined();
    expect(mavenPath(GAV, "demo-1.2.0-sources.jar").path).toBe("org/acme/demo/1.2.0/demo-1.2.0-sources.jar");
    expect(mavenPath({ ...GAV, artifactId: "core", version: "3.0" }, "whatever.pom").path).toBe("org/acme/core/3.0/core-3.0.pom");
    expect(mavenPath({ ...GAV, groupId: "" }, "demo-1.0.jar").problem).toBe("groupRequired");
    expect(mavenPath({ ...GAV, groupId: "org..acme" }, "demo-1.0.jar").problem).toBe("groupInvalid");
    expect(mavenPath({ ...GAV, version: "../x" }, "demo-1.0.jar").problem).toBe("segmentInvalid");
    expect(mavenPath(GAV, "notes.txt").problem).toBe("unknown");
    expect(extensionOf("a-1.0.tar.gz")).toBe("tar.gz");
    expect(extensionOf("Makefile")).toBe("");
    expect(wantsPom("a/b-1.0.jar")).toBe(true);
    expect(wantsPom("a/b-1.0-sources.jar")).toBe(false);
  });

  it("places Ansible collections and Chef cookbooks in their type folders", () => {
    expect(packageLayout("Ansible")).toBe("ansible");
    expect(packageLayout("npm")).toBeUndefined();
    expect(archiveFolder("ansible", "acme-tools-1.4.0.tar.gz")).toBe("acme/tools/1.4.0");
    expect(archiveFolder("chef", "nginx-12.0.1.tgz")).toBe("nginx/12.0.1");
    expect(archiveFolder("chef", "nginx.zip")).toBeUndefined();
    expect(deployPath("cookbooks", "nginx-12.0.1.tgz", { kind: "archive", layout: "chef" }).path).toBe("cookbooks/nginx/12.0.1/nginx-12.0.1.tgz");
    expect(deployPath("", "odd.tar.gz", { kind: "archive", layout: "ansible" }).path).toBe("odd.tar.gz");
    expect(acceptFor("chef", false)).toEqual({ "application/gzip": [".tar.gz", ".tgz"] });
    expect(acceptFor(undefined, true)).toEqual({ "application/zip": [".zip"] });
    expect(acceptFor(undefined, false)).toBeUndefined();
  });

  it("checks folders, bundles and properties", () => {
    expect(deployPath(" /a//b/ ", "f.bin", { kind: "plain" }).path).toBe("a/b/f.bin");
    expect(deployPath("", "f.bin", { kind: "plain" }).path).toBe("f.bin");
    expect(deployPath("a/../b", "f.bin", { kind: "plain" }).problem).toBe("invalid");
    expect(deployPath("x", "site.zip", { kind: "bundle" }).path).toBe("x/site.zip");
    expect(deployPath("x", "site.tar", { kind: "bundle" }).problem).toBe("notZip");
    expect(draftProperties([{ id: 1, key: " team ", values: "a, b,a" }, { id: 2, key: "", values: "" }])).toEqual({ props: { team: ["a", "b"] } });
    expect(draftProperties([{ id: 3, key: "bad key", values: "x" }]).problem).toEqual({ id: 3, kind: "invalid" });
    expect(draftProperties([{ id: 4, key: "k", values: " , " }]).problem).toEqual({ id: 4, kind: "values" });
    expect(matrixParams({ "build.name": ["web app"], tags: ["a;b", "c"] })).toBe(";build.name=web%20app;tags=a%3Bb,c");
  });

  it("digests files in hex", async () => {
    expect(await digestHex(new Blob(["abc"]), "SHA-1")).toBe("a9993e364706816aba3e25717850c26c9cd0d89d");
  });
});

/** Open the Deploy dialog of the folder shown at `url`. */
async function openDeploy(url: string, repo: string) {
  const user = userEvent.setup();
  const view = renderApp(url);
  // At a repository root the button is in the browser's toolbar, in a folder in the details pane.
  const browser = await screen.findByRole("region", { name: "Repository browser" });
  await user.click((await within(browser).findAllByRole("button", { name: "Deploy…" }))[0]);
  const dialog = await screen.findByRole("dialog", { name: `Deploy to ${repo}` });
  return { user, dialog, ...view };
}

/** A zip archive holding `files` uncompressed ("stored"), enough for the mock to list its entries. */
function storedZip(files: Record<string, string>): File {
  const enc = new TextEncoder();
  const parts: Uint8Array[] = [];
  for (const [name, text] of Object.entries(files)) {
    const n = enc.encode(name);
    const d = enc.encode(text);
    const h = new DataView(new ArrayBuffer(30));
    h.setUint32(0, 0x04034b50, true);
    h.setUint32(18, d.length, true);
    h.setUint32(22, d.length, true);
    h.setUint16(26, n.length, true);
    parts.push(new Uint8Array(h.buffer), n, d);
  }
  return file(parts, "site.zip", "application/zip");
}

describe("deploy dialog", () => {
  it("is offered on local and federated repositories only", async () => {
    const { unmount } = renderApp("/artifacts/libs-virtual/org/acme/");
    const details = await screen.findByRole("region", { name: "Details" });
    await within(details).findByText("libs-virtual");
    expect(within(details).queryByRole("button", { name: "Deploy…" })).not.toBeInTheDocument();
    unmount();

    const second = renderApp("/artifacts/libs-release-local/");
    expect(await within(await screen.findByRole("region", { name: "Repository browser" })).findByRole("button", { name: "Deploy…" })).toBeInTheDocument();
    second.unmount();

    // A container repository is filled with `docker push`: no upload, but its pull and push commands.
    renderApp("/artifacts/docker-local/?details=1");
    const docker = await screen.findByRole("region", { name: "Details" });
    expect(await within(docker).findByText("docker push arsenal.example.test/docker-local/<image>:<tag>", { exact: false })).toBeInTheDocument();
    expect(within(docker).getByText("docker-virtual")).toBeInTheDocument();
    expect(within(docker).queryByRole("button", { name: "Deploy…" })).not.toBeInTheDocument();
    expect(within(await screen.findByRole("region", { name: "Repository browser" })).queryByRole("button", { name: "Deploy…" })).toBeNull();
  });

  it("deploys a file with properties into the folder and opens it", async () => {
    const { user, dialog, router } = await openDeploy("/artifacts/libs-federated/", "libs-federated");
    const folder = within(dialog).getByRole("textbox", { name: "Target folder" });
    await user.type(folder, "tools/bin");
    await user.type(within(dialog).getByRole("textbox", { name: "Property 1 name" }), "team");
    await user.type(within(dialog).getByRole("textbox", { name: "Property 1 values" }), "web, ops");
    await user.upload(within(dialog).getByLabelText(DROP), file(["hello"], "tool.sh", "text/plain"));
    expect(await within(dialog).findByText("Deployed")).toBeInTheDocument();
    expect(within(dialog).getByText("libs-federated/tools/bin/tool.sh")).toBeInTheDocument();

    const item = state.storage["libs-federated/tools/bin/tool.sh"];
    expect(item?.size).toBe("5");
    expect(item?.checksums?.sha1).toBe("aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
    expect(item?.originalChecksums?.sha1).toBe(item?.checksums?.sha1);
    expect(state.properties["libs-federated/tools/bin/tool.sh"]).toEqual({ team: ["web", "ops"] });

    await user.click(within(dialog).getAllByRole("button", { name: "Close" })[0]);
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(await screen.findByText("Deployed libs-federated/tools/bin/tool.sh.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/artifacts/libs-federated/tools/bin/tool.sh");
  });

  it("deploys by Maven coordinates and generates the POM", async () => {
    const { user, dialog } = await openDeploy("/artifacts/libs-release-local/org/", "libs-release-local");
    expect(within(dialog).getByRole("switch", { name: "Deploy by Maven coordinates" })).toBeChecked();
    expect(within(dialog).getByText("Fix the fields above before choosing files.")).toBeInTheDocument();
    expect(within(dialog).getByText("Enter a group ID.")).toBeInTheDocument();
    expect(within(dialog).getByLabelText(DROP)).toBeDisabled();
    // The target folder is the folder being browsed; coordinates go below it, so clear it.
    await user.clear(within(dialog).getByRole("textbox", { name: "Target folder" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Group ID" }), "com.acme");
    expect(within(dialog).queryByText("Fix the fields above before choosing files.")).not.toBeInTheDocument();
    await user.upload(within(dialog).getByLabelText(DROP), file(["jar"], "widget-2.1.0.jar"));
    expect(await within(dialog).findByText("libs-release-local/com/acme/widget/2.1.0/widget-2.1.0.jar")).toBeInTheDocument();
    await within(dialog).findByText("Deployed");
    expect(state.storage["libs-release-local/com/acme/widget/2.1.0/widget-2.1.0.jar"]).toBeDefined();
    expect(state.storage["libs-release-local/com/acme/widget/2.1.0/widget-2.1.0.pom"]).toBeDefined();
  });

  it("links a large file the server already holds instead of uploading it", async () => {
    const content = "x".repeat(12 * 1024);
    const sha1 = await digestHex(new Blob([content]), "SHA-1");
    state.storage["libs-federated/old/big.bin"] = { repo: "libs-federated", path: "/old/big.bin", size: String(content.length), checksums: { sha1 } };
    let bodies = 0;
    server.events.on("request:start", ({ request }) => {
      if (request.method === "PUT" && request.headers.get("X-Checksum-Deploy") !== "true") bodies++;
    });
    const { user, dialog } = await openDeploy("/artifacts/libs-federated/", "libs-federated");
    await user.upload(within(dialog).getByLabelText(DROP), file([content], "big.bin"));
    expect(await within(dialog).findByText("Deployed (content already on the server)")).toBeInTheDocument();
    expect(state.storage["libs-federated/big.bin"]?.checksums?.sha1).toBe(sha1);
    expect(bodies).toBe(0);
    server.events.removeAllListeners();
  });

  it("uploads a large file the server does not hold after the checksum deploy misses", async () => {
    const { user, dialog } = await openDeploy("/artifacts/libs-federated/", "libs-federated");
    await user.upload(within(dialog).getByLabelText(DROP), file(["y".repeat(11 * 1024)], "fresh.bin"));
    expect(await within(dialog).findByText("Deployed")).toBeInTheDocument();
    expect(state.storage["libs-federated/fresh.bin"]?.size).toBe(String(11 * 1024));
  });

  it("unpacks a zip bundle into the folder", async () => {
    const { user, dialog } = await openDeploy("/artifacts/libs-federated/", "libs-federated");
    await user.type(within(dialog).getByRole("textbox", { name: "Target folder" }), "site");
    await user.click(within(dialog).getByRole("switch", { name: "Deploy as a bundle" }));
    await user.upload(within(dialog).getByLabelText(DROP), storedZip({ "index.html": "<p>hi</p>", "css/app.css": "p{}" }));
    expect(await within(dialog).findByText("Deployed")).toBeInTheDocument();
    expect(state.storage["libs-federated/site/index.html"]?.size).toBe("9");
    expect(state.storage["libs-federated/site/css/app.css"]).toBeDefined();
    expect(state.storage["libs-federated/site/site.zip"]).toBeUndefined();
    await user.click(within(dialog).getAllByRole("button", { name: "Close" })[0]);
    expect(await screen.findByText("Deployed 1 file(s) to libs-federated.")).toBeInTheDocument();
  });

  it("deploys a Chef cookbook and an Ansible collection to their type folders", async () => {
    const chef = await openDeploy("/artifacts/chef-local/", "chef-local");
    expect(within(chef.dialog).getByRole("switch", { name: "Use the Chef cookbook layout" })).toBeChecked();
    expect(within(chef.dialog).getByLabelText(DROP)).toHaveAttribute("accept", "application/gzip,.tar.gz,.tgz");
    await chef.user.upload(within(chef.dialog).getByLabelText(DROP), file(["cookbook"], "nginx-12.0.1.tgz", "application/gzip"));
    expect(await within(chef.dialog).findByText("Deployed")).toBeInTheDocument();
    expect(state.storage["chef-local/nginx/12.0.1/nginx-12.0.1.tgz"]).toBeDefined();
    chef.unmount();

    const ansible = await openDeploy("/artifacts/ansible-local/", "ansible-local");
    await ansible.user.upload(within(ansible.dialog).getByLabelText(DROP), file(["collection"], "acme-tools-1.4.0.tar.gz", "application/gzip"));
    expect(await within(ansible.dialog).findByText("Deployed")).toBeInTheDocument();
    expect(state.storage["ansible-local/acme/tools/1.4.0/acme-tools-1.4.0.tar.gz"]).toBeDefined();
  });

  it("shows the server's refusal per file and flags invalid fields", async () => {
    server.use(http.put("*/artifactory/*", () => HttpResponse.json({ errors: [{ status: 403, message: "No deploy permission on libs-federated" }] }, { status: 403 })));
    const { user, dialog } = await openDeploy("/artifacts/libs-federated/", "libs-federated");
    const folder = within(dialog).getByRole("textbox", { name: "Target folder" });
    await user.type(folder, "a/../b");
    expect(folder).toHaveAttribute("aria-invalid", "true");
    expect(within(dialog).getByText('A path cannot contain "." or ".." segments.')).toBeInTheDocument();
    expect(within(dialog).getByLabelText(DROP)).toBeDisabled();
    await user.clear(folder);

    await user.type(within(dialog).getByRole("textbox", { name: "Property 1 name" }), "bad key");
    expect(within(dialog).getByRole("textbox", { name: "Property 1 name" })).toHaveAttribute("aria-invalid", "true");
    await user.click(within(dialog).getByRole("button", { name: "Remove property 1" }));
    expect(within(dialog).getByLabelText(DROP)).toBeEnabled();

    await user.upload(within(dialog).getByLabelText(DROP), file(["z"], "z.txt"));
    expect(await within(dialog).findByText("No deploy permission on libs-federated")).toBeInTheDocument();
    expect(state.storage["libs-federated/z.txt"]).toBeUndefined();
  });

  it("shows Dutch labels", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/libs-federated/", "nl");
    const browser = await screen.findByRole("region", { name: "Repositorybrowser" });
    await user.click(await within(browser).findByRole("button", { name: "Uploaden…" }));
    const dialog = await screen.findByRole("dialog", { name: "Uploaden naar libs-federated" });
    expect(within(dialog).getByLabelText("Sleep bestanden hierheen of klik om bestanden te kiezen om te uploaden")).toBeInTheDocument();
  });
});
