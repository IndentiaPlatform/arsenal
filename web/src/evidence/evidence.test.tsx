import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { contentEvidence, evidenceList } from "../api/evidence";
import { state } from "../mocks/handlers";
import { renderApp } from "../test/render";
import { bySubject, downloadName, evidenceRows, MAX_RENDERED_LINES, provider, shortType, viewable } from "./model";

const PACKAGE = "/packages/maven/org.acme%3Ademo/1.2.0?tab=evidence";
const RUN = "/builds/arsenal-backend/42?project=alpha&tab=evidence";
const BUNDLE = "/release-bundles/arsenal-release/1.2.0?project=alpha";
const JAR = "/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar";

const region = () => screen.findByRole("region", { name: "Evidence" });
const rows = async () => {
  const table = await within(await region()).findByRole("table");
  return within(table).getAllByRole("row").slice(1);
};
/** Tabs activate on focus (see details.test.tsx: clicks do not reach them under the file browser). */
/** Expands a package row of the content graph (packages start collapsed). */
const expand = async (user: ReturnType<typeof userEvent.setup>, label: string) => {
  const row = (await screen.findByText(label)).closest("tr")!;
  await user.click(within(row).getByRole("button", { name: "Expand" }));
};
const openTab = async (el: HTMLElement) => {
  el.focus();
  await waitFor(() => expect(el).toHaveAttribute("aria-selected", "true"));
};

beforeEach(() => {
  Object.assign(URL, { createObjectURL: vi.fn(() => "blob:mock"), revokeObjectURL: vi.fn() });
});

describe("evidence model", () => {
  it("names the type and provider of a predicate", () => {
    expect(provider("https://slsa.dev/provenance/v1")).toBe("SLSA");
    expect(provider("https://github.com/attestations/x")).toBe("GitHub");
    expect(provider("https://tools.example.test/a")).toBe("tools.example.test");
    expect(provider("not a url")).toBeUndefined();
    expect(shortType({ predicate_type: "https://slsa.dev/provenance/v1" })).toBe("provenance");
    expect(shortType({ predicate_type: "https://in-toto.io/attestation/test-result/v0.1" })).toBe("test-result");
    expect(shortType({ predicate_type: "https://x.test/a", predicate_slug: " sbom " })).toBe("sbom");
    expect(shortType({ name: "only-a-name" })).toBe("only-a-name");
  });

  it("lists rows newest first, once each, and filters by subject", () => {
    const list = evidenceRows([
      { records: [{ id: "a", created_at: "2026-01-01T00:00:00Z", subject: { repo_path: "/r/x/a.jar" } }], subject: "fallback" },
      { records: [{ id: "b", created_at: "2026-02-01T00:00:00Z" }, { id: "a" }], subject: "bundle 1", origin: "bundle" },
    ]);
    expect(list.map((r) => [r.id, r.subject, r.verified, r.origin])).toEqual([
      ["b", "bundle 1", false, "bundle"],
      ["a", "r/x/a.jar", false, undefined],
    ]);
    expect(bySubject(list, "r/x").map((r) => r.id)).toEqual(["a"]);
    expect(bySubject(list, "r/x/a.jar").map((r) => r.id)).toEqual(["a"]);
    expect(bySubject(list, "r/xy")).toEqual([]);
    expect(bySubject(list, null)).toHaveLength(2);
  });

  it("caps rendered documents and names downloads", () => {
    expect(viewable({ a: 1 })).toEqual({ text: '{\n  "a": 1\n}', lines: 3, tooLong: false });
    const long = Array.from({ length: MAX_RENDERED_LINES }, (_, i) => i);
    expect(viewable(long).tooLong).toBe(true);
    expect(viewable(long.slice(0, MAX_RENDERED_LINES - 2)).tooLong).toBe(false);
    expect(downloadName({ id: "ev 1", predicate_type: "https://slsa.dev/provenance/v1" })).toBe("provenance-ev_1.json");
  });

  it("reads list and GraphQL answers", () => {
    expect(evidenceList([{ id: "a" }, { id: "" } as never, null as never])).toEqual([{ id: "a" }]);
    expect(evidenceList({ evidence: [{ id: "b" }] })).toEqual([{ id: "b" }]);
    expect(evidenceList(undefined)).toEqual([]);
    const records = contentEvidence({
      releaseBundleVersion: {
        getVersion: {
          artifactsConnection: { edges: [{ node: { path: "r/a.jar", evidenceConnection: { edges: [{ node: { id: "e1", predicateType: "t", verified: true } }, { node: {} }] } } }] },
        },
      },
    });
    expect(records).toEqual([
      { id: "e1", name: undefined, predicate_type: "t", predicate_slug: undefined, created_at: undefined, created_by: undefined, verified: true, download_path: undefined, subject: { repo_path: "r/a.jar" } },
    ]);
    expect(contentEvidence(null)).toEqual([]);
  });
});

describe("evidence tab", () => {
  it("lists a package version's evidence, filtered by repository", async () => {
    const user = userEvent.setup();
    renderApp(PACKAGE);
    const list = await rows();
    expect(list).toHaveLength(2);
    expect(within(list[0]!).getByText("sbom")).toBeInTheDocument();
    expect(within(list[0]!).getByText("CycloneDX")).toBeInTheDocument();
    expect(within(list[1]!).getByText("provenance")).toBeInTheDocument();
    expect(within(list[1]!).getByText("SLSA")).toBeInTheDocument();
    expect(within(list[1]!).getByText("Verified")).toBeInTheDocument();
    expect(within(list[1]!).getByText("ci-bot")).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText("Repository"), "libs-release-local");
    await waitFor(() => expect(state.evidenceCalls.some((c) => c.includes("repository_key=libs-release-local"))).toBe(true));
    expect(state.evidenceCalls.find((c) => c.startsWith("search:"))).toContain("package_name=org.acme%3Ademo");
  });

  it("opens the viewer with predicate, spec and signature, and downloads the record", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(PACKAGE);
    const list = await rows();
    await user.click(within(list[1]!).getByRole("button", { name: /^View provenance/ }));
    const drawer = await screen.findByRole("complementary", { name: "Evidence provenance" });
    await waitFor(() => expect(router.state.location.search).toContain("evidence=ev-prov-demo"));
    expect(await within(drawer).findByText(/runDetails/)).toBeInTheDocument();
    await openTab(within(drawer).getByRole("tab", { name: "Spec" }));
    expect(await within(drawer).findByText(/in-toto\.io\/Statement\/v1/)).toBeInTheDocument();
    await openTab(within(drawer).getByRole("tab", { name: "Signature" }));
    expect(within(drawer).getByText("release-gpg")).toBeInTheDocument();
    expect(within(drawer).getByText("9F:3A:11:7C")).toBeInTheDocument();
    await user.click(within(drawer).getAllByRole("button", { name: "Download" }).at(-1)!);
    await waitFor(() => expect(URL.createObjectURL).toHaveBeenCalled());
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Evidence provenance" })).not.toBeInTheDocument());
    expect(router.state.location.search).not.toContain("evidence=");
  });

  it("offers documents over 3000 lines as a download only", async () => {
    const user = userEvent.setup();
    renderApp(PACKAGE);
    const list = await rows();
    await user.click(within(list[0]!).getByRole("button", { name: /^View sbom/ }));
    const drawer = await screen.findByRole("complementary", { name: "Evidence sbom" });
    expect(await within(drawer).findByText(/more than the 3000 shown here/)).toBeInTheDocument();
    expect(within(drawer).queryByText(/dep-1/)).not.toBeInTheDocument();
    await user.click(within(drawer).getAllByRole("button", { name: "Download" })[0]!);
    await waitFor(() => expect(URL.createObjectURL).toHaveBeenCalled());
  });

  it("lets admins delete evidence after confirming, and shows refusals", async () => {
    const user = userEvent.setup();
    renderApp(PACKAGE);
    let list = await rows();
    state.brokenEvidence = ["delete"];
    await user.click(within(list[1]!).getByRole("button", { name: /^Delete provenance/ }));
    let dialog = await screen.findByRole("alertdialog", { name: "Delete evidence provenance?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete evidence" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Evidence delete failed");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    state.brokenEvidence = [];
    list = await rows();
    await user.click(within(list[1]!).getByRole("button", { name: /^Delete provenance/ }));
    dialog = await screen.findByRole("alertdialog", { name: "Delete evidence provenance?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete evidence" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(state.evidenceCalls).toContain("delete:ev-prov-demo");
    expect(await screen.findByRole("status")).toHaveTextContent("Evidence provenance deleted.");
    await waitFor(async () => expect(await rows()).toHaveLength(1));
  });

  it("hides delete from non-admins", async () => {
    state.isAdmin = false;
    const user = userEvent.setup();
    renderApp(PACKAGE);
    const list = await rows();
    expect(within(list[0]!).queryByRole("button", { name: /^Delete/ })).not.toBeInTheDocument();
    await user.click(within(list[0]!).getByRole("button", { name: /^View sbom/ }));
    const drawer = await screen.findByRole("complementary", { name: "Evidence sbom" });
    expect(within(drawer).queryByRole("button", { name: "Delete evidence" })).not.toBeInTheDocument();
  });

  it("shows an error with retry, and the empty state", async () => {
    const user = userEvent.setup();
    state.brokenEvidence = ["entity"];
    renderApp(RUN);
    const alert = await within(await region()).findByRole("alert");
    expect(alert).toHaveTextContent("Evidence entity failed");
    state.brokenEvidence = [];
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(await rows()).toHaveLength(1);
    state.evidence = [];
    renderApp("/builds/nightly/2026.11.21?tab=evidence");
    expect(await screen.findByText("No evidence yet")).toBeInTheDocument();
  });

  it("shows the viewer's own error with retry", async () => {
    const user = userEvent.setup();
    state.brokenEvidence = ["id"];
    renderApp(`${RUN}&evidence=ev-tests-42`);
    const drawer = await screen.findByRole("complementary", { name: "Evidence" });
    const alert = await within(drawer).findByRole("alert");
    state.brokenEvidence = [];
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("complementary", { name: "Evidence test-result" })).toBeInTheDocument();
  });

  it("lists a file's evidence in the artifact browser", async () => {
    renderApp(JAR);
    const details = await screen.findByRole("region", { name: "Details" });
    await openTab(await within(details).findByRole("tab", { name: "Evidence" }));
    expect(await rows()).toHaveLength(2);
    expect(state.evidenceCalls).toContain("subject:libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar");
  });
});

describe("release bundle version evidence", () => {
  it("lists the bundle's own evidence and that of its files", async () => {
    renderApp(`${BUNDLE}&tab=evidence`);
    const list = await rows();
    expect(list.map((r) => within(r).getAllByRole("cell")[1]!.textContent)).toEqual(["qa-approvalexample.test", "workflowGitHub", "sbomCycloneDX", "provenanceSLSA"]);
    expect(within(list[0]!).getByText("Bundle")).toBeInTheDocument();
    expect(within(list[1]!).getByText("Not verified")).toBeInTheDocument();
    expect(state.evidenceCalls).toEqual(expect.arrayContaining(["entity:release-bundle:arsenal-release:1.2.0:alpha", "graphql:arsenal-release/1.2.0"]));
  });

  it("keeps the bundle's evidence when its contents cannot be read", async () => {
    const user = userEvent.setup();
    state.brokenEvidence = ["graphql"];
    renderApp(`${BUNDLE}&tab=evidence`);
    const alert = await within(await region()).findByRole("alert");
    expect(alert).toHaveTextContent("Evidence of the contents could not be loaded: Evidence graph unavailable");
    expect(await rows()).toHaveLength(1);
    state.brokenEvidence = [];
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    await waitFor(async () => expect(await rows()).toHaveLength(4));
  });

  it("opens a file's evidence from the content graph", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(`${BUNDLE}&tab=graph`);
    await expand(user, "arsenal/web 1.2.0");
    await user.click(await screen.findByRole("button", { name: "View evidence of arsenal/web 1.2.0" }));
    await waitFor(() => expect(router.state.location.search).toContain("subject=docker-local"));
    // One record for that file: its predicate opens straight away.
    const drawer = await screen.findByRole("complementary", { name: "Evidence workflow" });
    expect(await within(drawer).findByText(/refs\/heads\/main/)).toBeInTheDocument();
    expect(screen.getByText("Showing the evidence of docker-local/arsenal/web/1.2.0/manifest.json.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show all evidence" }));
    expect(await rows()).toHaveLength(4);
  });

  it("filters to a package's files when it has several with evidence", async () => {
    const user = userEvent.setup();
    renderApp(`${BUNDLE}&tab=graph`);
    await expand(user, "org.acme:demo 1.2.0");
    await user.click(await screen.findByRole("button", { name: "View evidence of org.acme:demo 1.2.0" }));
    expect(await rows()).toHaveLength(2);
    expect(screen.queryByRole("complementary", { name: /^Evidence/ })).not.toBeInTheDocument();
  });
});
