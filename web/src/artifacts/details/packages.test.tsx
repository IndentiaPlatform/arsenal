import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { DOCKER } from "../../mocks/data";
import { state } from "../../mocks/handlers";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import {
  blobFile,
  digestManifestPath,
  dockerTagOf,
  formatFields,
  imageLabels,
  imageSize,
  infoFormat,
  layerRows,
  platformLabel,
  pypiCoordinates,
  shortDigest,
  splitDebianFields,
} from "./packageModel";

const details = () => screen.findByRole("region", { name: "Details" });
const tab = async (name: string) => within(await details()).findByRole("tab", { name });
/** Tabs activate on focus; the file browser's resize handles swallow pointer events in jsdom. */
const openTab = async (name: string) => {
  const el = await tab(name);
  el.focus();
  await waitFor(() => expect(el).toHaveAttribute("aria-selected", "true"));
  return within(await details()).findByRole("region", { name });
};

describe("package info model", () => {
  it("picks the info tab by package type and file name", () => {
    expect(infoFormat("Pypi", "requests/2.32.0/requests-2.32.0-py3-none-any.whl")).toBe("pypi");
    expect(infoFormat("pypi", "misc/notes.txt")).toBeUndefined();
    expect(infoFormat("Debian", "pool/a_1_amd64.deb")).toBe("debian");
    expect(infoFormat("deb", "pool/a_1_amd64.deb")).toBe("debian");
    expect(infoFormat("Helm", "demo-0.3.0.tgz")).toBe("helm");
    expect(infoFormat("Helm", "index.yaml")).toBeUndefined();
    expect(infoFormat("cran", "src/contrib/x_1.0.tar.gz")).toBe("cran");
    expect(infoFormat("Conda", "noarch/t-1-py_0.conda")).toBe("conda");
    expect(infoFormat("Maven", "a/b/1/b-1.jar")).toBeUndefined();
  });

  it("reads PyPI coordinates from properties or the file name", () => {
    expect(pypiCoordinates("x/whatever.whl", { "pypi.name": ["Foo"], "pypi.version": ["1"] })).toEqual({ name: "Foo", version: "1" });
    expect(pypiCoordinates("r/requests-2.32.0-py3-none-any.whl")).toEqual({ name: "requests", version: "2.32.0" });
    expect(pypiCoordinates("r/my-pkg-1.0.tar.gz")).toEqual({ name: "my-pkg", version: "1.0" });
    expect(pypiCoordinates("r/README.txt")).toBeUndefined();
    expect(pypiCoordinates("r/noversion.tar.gz")).toBeUndefined();
  });

  it("turns prefixed properties into fields and separates a Debian failure", () => {
    const fields = formatFields({ "deb.version": ["1"], "deb.name": ["a"], "deb.index.failure": ["bad"], other: ["x"], "deb.": ["y"] }, "deb.");
    expect(fields.map((f) => f.label)).toEqual(["index.failure", "name", "version"]);
    const { control, failure } = splitDebianFields(fields);
    expect(control.map((f) => f.label)).toEqual(["name", "version"]);
    expect(failure).toBe("bad");
    expect(splitDebianFields(control).failure).toBeUndefined();
  });

  it("recognises container tags", () => {
    expect(dockerTagOf("docker", "app/1.0/manifest.json", true)).toMatchObject({ image: "app", tag: "1.0", folder: "app/1.0", confirmed: true });
    expect(dockerTagOf("oci", "lib/app/multi/list.manifest.json", true)).toMatchObject({ image: "lib/app", tag: "multi", manifest: "list.manifest.json" });
    expect(dockerTagOf("docker", "app/1.0/sha256__abc", true)).toBeUndefined();
    expect(dockerTagOf("docker", "manifest.json", true)).toBeUndefined();
    expect(dockerTagOf("docker", "app/1.0", false)).toMatchObject({ image: "app", tag: "1.0", confirmed: false });
    expect(dockerTagOf("docker", "app", false)).toBeUndefined();
    expect(dockerTagOf("docker", "app/_uploads", false)).toBeUndefined();
    expect(dockerTagOf("docker", "app/sha256:abc", false)).toBeUndefined();
    expect(dockerTagOf("npm", "app/1.0", false)).toBeUndefined();
  });

  it("builds layer rows like docker history", () => {
    const manifest = { config: { digest: "sha256:c", size: 10 }, layers: [{ digest: "sha256:111111111111aaaa", size: 5 }, { digest: "sha256:2", size: 7 }] };
    expect(imageSize(manifest)).toBe(22);
    const rows = layerRows(manifest, {
      history: [{ created_by: "/bin/sh -c #(nop) ADD x /" }, { created_by: "CMD", empty_layer: true }, { created_by: "RUN y" }],
    });
    expect(rows.map((r) => [r.id, r.size, r.command])).toEqual([
      ["111111111111", 5, "ADD x /"],
      ["", 0, "CMD"],
      ["2", 7, "RUN y"],
    ]);
    expect(layerRows(manifest).map((r) => r.digest)).toEqual(["sha256:111111111111aaaa", "sha256:2"]);
    // A history shorter than the layers still lists every layer.
    expect(layerRows(manifest, { history: [{ created_by: "ADD" }] })).toHaveLength(2);
  });

  it("formats digests, platforms and labels", () => {
    expect(shortDigest(`sha256:${"f".repeat(64)}`)).toBe("ffffffffffff");
    expect(blobFile("sha256:abc")).toBe("sha256__abc");
    expect(digestManifestPath("app", "sha256:abc")).toBe("app/sha256:abc/manifest.json");
    expect(platformLabel({ os: "linux", architecture: "arm64", variant: "v8" })).toBe("linux/arm64/v8");
    expect(platformLabel(undefined)).toBe("");
    expect(imageLabels({ config: { Labels: { b: "2", a: "1" } } })).toEqual([
      { key: "a", value: "1" },
      { key: "b", value: "2" },
    ]);
    expect(imageLabels(undefined, { "docker.label.x": ["1", "2"], "docker.os": ["linux"] })).toEqual([{ key: "x", value: "1, 2" }]);
  });
});

describe("package info tabs", () => {
  it("shows PyPI metadata from the JSON API", async () => {
    renderApp("/artifacts/pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl");
    const panel = await openTab("PyPI info");
    expect(await within(panel).findByText("Python HTTP for Humans.")).toBeInTheDocument();
    expect(within(panel).getByText(">=3.8")).toBeInTheDocument();
    expect(within(panel).getByText("idna<4,>=2.5")).toBeInTheDocument();
    expect(within(panel).getByRole("cell", { name: "requests-2.32.0.tar.gz" })).toBeInTheDocument();
  });

  it("reads PyPI coordinates from the file name and shows API errors with a retry", async () => {
    const user = userEvent.setup();
    let calls = 0;
    server.use(
      http.get("*/artifactory/api/pypi/:repo/pypi/:pkg/:ver/json", ({ params }) => {
        calls++;
        expect(params).toMatchObject({ pkg: "requests", ver: "2.32.0" });
        return HttpResponse.json({ errors: [{ status: 403, message: "Upstream unavailable" }] }, { status: 403 });
      }),
    );
    renderApp("/artifacts/pypi-local/requests/2.32.0/requests-2.32.0.tar.gz");
    const panel = await openTab("PyPI info");
    expect(await within(panel).findByText("Upstream unavailable")).toBeInTheDocument();
    await user.click(within(panel).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(calls).toBe(2));
  });

  it("has no info tab for files of another kind", async () => {
    renderApp("/artifacts/pypi-local/misc/notes.txt");
    await tab("General");
    expect(within(await details()).queryByRole("tab", { name: "PyPI info" })).not.toBeInTheDocument();
  });

  it("shows Debian control fields and an indexing failure", async () => {
    renderApp("/artifacts/debian-local/pool/hello_1.0_amd64.deb");
    const panel = await openTab("Debian info");
    expect(await within(panel).findByRole("cell", { name: "Team A <team-a@example.org>" })).toBeInTheDocument();
    expect(within(panel).getByText("testing")).toBeInTheDocument();
    expect(within(panel).queryByText("Indexing failed")).not.toBeInTheDocument();
  });

  it("shows why a Debian package could not be indexed", async () => {
    renderApp("/artifacts/debian-local/pool/broken_0.1_amd64.deb");
    const panel = await openTab("Debian info");
    expect(await within(panel).findByText("Indexing failed")).toBeInTheDocument();
    expect(within(panel).getByText("Missing control file in package archive")).toBeInTheDocument();
  });

  it("shows chart and CRAN metadata, and an empty state for an unindexed Conda package", async () => {
    const { unmount } = renderApp("/artifacts/helm-local/demo-0.3.0.tgz");
    let panel = await openTab("Chart info");
    expect(await within(panel).findByRole("cell", { name: "appVersion" })).toBeInTheDocument();
    expect(within(panel).getByRole("cell", { name: "1.4.2" })).toBeInTheDocument();
    expect(within(panel).queryByText("chart.name")).not.toBeInTheDocument();
    unmount();

    const cran = renderApp("/artifacts/cran-local/src/contrib/mypkg_1.0.tar.gz");
    panel = await openTab("CRAN info");
    expect(await within(panel).findByRole("cell", { name: "R (>= 4.1)" })).toBeInTheDocument();
    cran.unmount();

    renderApp("/artifacts/conda-local/noarch/tool-1.0-py_0.tar.bz2");
    panel = await openTab("Conda info");
    expect(await within(panel).findByText(/No Conda info metadata has been recorded/)).toBeInTheDocument();
  });

  it("shows a properties error with a retry", async () => {
    server.use(http.get("*/artifactory/api/storage/helm-local/demo-0.3.0.tgz", ({ request }) =>
      new URL(request.url).searchParams.has("properties")
        ? HttpResponse.json({ errors: [{ status: 403, message: "Property store down" }] }, { status: 403 })
        : undefined,
    ));
    renderApp("/artifacts/helm-local/demo-0.3.0.tgz");
    const panel = await openTab("Chart info");
    expect(await within(panel).findByText("Property store down")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });
});

describe("container tag tabs", () => {
  it("shows tag info, layers and labels of an image manifest", async () => {
    renderApp("/artifacts/docker-local/app/1.0/manifest.json");
    let panel = await openTab("Tag info");
    expect(await within(panel).findByText(DOCKER.manifestDigest)).toBeInTheDocument();
    expect(within(panel).getByText("linux/amd64")).toBeInTheDocument();
    expect(within(panel).getByText("application/vnd.oci.image.manifest.v1+json")).toBeInTheDocument();
    // 1470 + 3,000,000 + 25,000 bytes
    expect(within(panel).getByText(/^2[.,]9 MB$/)).toBeInTheDocument();

    panel = await openTab("Layers");
    expect(await within(panel).findByText("COPY app /usr/local/bin/app # buildkit")).toBeInTheDocument();
    expect(within(panel).getByText('CMD ["sh"]')).toBeInTheDocument();
    expect(within(panel).getByText("111111111111")).toBeInTheDocument();
    expect(within(panel).getAllByRole("row")).toHaveLength(4);

    panel = await openTab("Labels");
    expect(await within(panel).findByText("org.opencontainers.image.version")).toBeInTheDocument();
    expect(within(panel).getByText("team-a")).toBeInTheDocument();
    expect(within(await details()).queryByRole("tab", { name: "Manifest list" })).not.toBeInTheDocument();
  });

  it("recognises a tag folder through the image's tag list", async () => {
    renderApp("/artifacts/docker-local/app/1.0/?details=1");
    const panel = await openTab("Tag info");
    expect(await within(panel).findByText(DOCKER.manifestDigest)).toBeInTheDocument();
    expect(await tab("Layers")).toBeInTheDocument();
  });

  it("does not treat other folders as tags", async () => {
    renderApp("/artifacts/docker-local/app/?details=1");
    await tab("General");
    // The tag list of the parent does not name "app".
    await new Promise((r) => setTimeout(r, 50));
    expect(within(await details()).queryByRole("tab", { name: "Tag info" })).not.toBeInTheDocument();
  });

  it("lists the platforms of a multi-arch tag and greys out the ones not stored", async () => {
    renderApp("/artifacts/docker-local/app/multi/?details=1");
    const info = await openTab("Tag info");
    expect(await within(info).findByText(DOCKER.listDigest)).toBeInTheDocument();
    expect(within(info).getByText("2")).toBeInTheDocument();

    const panel = await openTab("Manifest list");
    const stored = await within(panel).findByRole("link", { name: "linux/amd64" });
    expect(stored).toHaveAttribute("href", `/artifacts/docker-local/app/${encodeURIComponent(DOCKER.amd64)}/manifest.json`);
    expect(await within(panel).findByText("Not stored")).toBeInTheDocument();
    expect(within(panel).getByText("Stored")).toBeInTheDocument();
    const missing = within(panel).getByText("linux/arm64/v8");
    expect(missing.closest("a")).toBeNull();
    expect(missing).toHaveClass("opacity-60");
    expect(within(await details()).queryByRole("tab", { name: "Layers" })).not.toBeInTheDocument();
  });

  it("shows a manifest error with a retry", async () => {
    const user = userEvent.setup();
    let calls = 0;
    server.use(
      http.get("*/artifactory/docker-local/app/1.0/manifest.json", () => {
        calls++;
        return HttpResponse.json({ errors: [{ status: 403, message: "Storage offline" }] }, { status: 403 });
      }),
    );
    renderApp("/artifacts/docker-local/app/1.0/?details=1");
    const panel = await openTab("Tag info");
    expect(await within(panel).findByText("Storage offline")).toBeInTheDocument();
    const before = calls;
    await user.click(within(panel).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(calls).toBe(before + 1));
  });

  it("falls back to the label properties and reports a missing image config", async () => {
    server.use(http.get(`*/artifactory/docker-local/app/1.0/${blobFile(DOCKER.config)}`, () =>
      HttpResponse.json({ errors: [{ status: 404, message: "Could not find resource" }] }, { status: 404 }),
    ));
    renderApp("/artifacts/docker-local/app/1.0/manifest.json");
    let panel = await openTab("Layers");
    expect(await within(panel).findByText(/creation times and commands are missing/)).toBeInTheDocument();
    expect(within(panel).getAllByRole("row")).toHaveLength(3);
    panel = await openTab("Labels");
    expect(await within(panel).findByText("maintainer")).toBeInTheDocument();
  });

  it("shows the tabs to non-admins too (no admin actions)", async () => {
    state.isAdmin = false;
    renderApp("/artifacts/docker-local/app/1.0/manifest.json");
    expect(await tab("Tag info")).toBeInTheDocument();
    expect(within(await details()).queryByRole("tab", { name: "Effective permissions" })).not.toBeInTheDocument();
  });
});
