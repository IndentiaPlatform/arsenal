import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  copyName,
  layoutPatch,
  nameProblem,
  packageSettingsPatch,
  patternProblem,
  propertyProblems,
  propertySetPatch,
  readConfig,
  switchValue,
  testLayout,
  withKind,
} from "./configModel";

const MAVEN = state.layouts.find((l) => l.name === "maven-2-default")!;
const TEAM = state.layouts.find((l) => l.name === "team-builds")!;

/** Replace a field's text. `user.type` reads `[` and `{` as key names, so paste instead. */
async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const rows = async () => within(await screen.findByRole("table")).getAllByRole("row").slice(1);

describe("configuration model", () => {
  it("reads the sections of a descriptor with a namespace", () => {
    const xml = `<?xml version="1.0"?><config xmlns="urn:x"><urlBase>https://a</urlBase>
      <indexer><enabled>true</enabled><cronExp>0 0 1 * * ?</cronExp><includedRepositories><repositoryRef>a</repositoryRef><repositoryRef>b</repositoryRef></includedRepositories></indexer>
      <repoLayouts><repoLayout><name>l1</name><artifactPathPattern>[org]/[module]/[baseRev].[ext]</artifactPathPattern><distinctiveDescriptorPathPattern>false</distinctiveDescriptorPathPattern><folderIntegrationRevisionRegExp>.*</folderIntegrationRevisionRegExp><fileIntegrationRevisionRegExp>.*</fileIntegrationRevisionRegExp></repoLayout></repoLayouts>
      <propertySets><propertySet><name>s</name><properties><property><name>p</name><predefinedValues><predefinedValue><value>v</value><defaultValue>true</defaultValue></predefinedValue></predefinedValues><closedPredefinedValues>true</closedPredefinedValues><multipleChoice>false</multipleChoice></property></properties></propertySet></propertySets>
      <packageSettings><rpm><weakDependencies>true</weakDependencies></rpm></packageSettings></config>`;
    const c = readConfig(xml)!;
    expect(c.indexer).toEqual({ enabled: true, cronExp: "0 0 1 * * ?", includedRepositories: ["a", "b"] });
    expect(c.layouts).toEqual([
      { name: "l1", artifactPathPattern: "[org]/[module]/[baseRev].[ext]", distinctiveDescriptorPathPattern: false, descriptorPathPattern: "", folderIntegrationRevisionRegExp: ".*", fileIntegrationRevisionRegExp: ".*" },
    ]);
    // A set without <visible> is offered.
    expect(c.propertySets).toEqual([
      { name: "s", visible: true, properties: [{ name: "p", closedPredefinedValues: true, multipleChoice: false, predefinedValues: [{ value: "v", defaultValue: true }] }] },
    ]);
    expect(c.packages).toEqual({ rpm: { weakDependencies: true } });
    expect(readConfig("<config/>")).toEqual({ layouts: [], propertySets: [], indexer: { enabled: false, cronExp: "0 23 5 * * ?", includedRepositories: [] }, packages: {} });
    expect(readConfig("not xml")).toBeUndefined();
    expect(readConfig("<other/>")).toBeUndefined();
    expect(readConfig("")).toBeUndefined();
  });

  it("tests paths against a layout", () => {
    expect(testLayout(MAVEN, "/org/example/app/1.0-SNAPSHOT/app-1.0-20260101.120000-3-sources.jar")).toEqual({
      matched: "artifact",
      tokens: { orgPath: "org/example", module: "app", baseRev: "1.0", folderItegRev: "SNAPSHOT", fileItegRev: "20260101.120000-3", classifier: "sources", ext: "jar" },
      integration: true,
      org: "org.example",
    });
    expect(testLayout(MAVEN, "org/example/app/1.0/app-1.0.tar.gz")).toMatchObject({ matched: "artifact", tokens: { baseRev: "1.0", ext: "tar.gz" }, integration: false });
    // The module must repeat in the file name.
    expect(testLayout(MAVEN, "org/example/app/1.0/other-1.0.jar")).toEqual({ matched: false });
    expect(testLayout(TEAM, "acme/tool/2.1/tool-2.1-20261120-linux.zip")).toMatchObject({
      matched: "artifact",
      tokens: { org: "acme", module: "tool", baseRev: "2.1", fileItegRev: "20261120", platform: "linux", ext: "zip" },
    });
    expect(testLayout(TEAM, "acme/tool/2.1/tool-2.1-solaris.zip")).toEqual({ matched: false });
    const ivy = { ...MAVEN, artifactPathPattern: "[org]/[module]/[baseRev]/jars/[module]-[baseRev].[ext]", descriptorPathPattern: "[org]/[module]/[baseRev]/ivy-[baseRev].xml" };
    expect(testLayout(ivy, "acme/tool/2.1/ivy-2.1.xml")).toMatchObject({ matched: "descriptor", tokens: { org: "acme", module: "tool" } });
    expect(testLayout({ ...MAVEN, artifactPathPattern: "[org]/([module]" }, "a/b")).toEqual({ error: true });
  });

  it("checks names and patterns", () => {
    expect(nameProblem(" ", [])).toBe("required");
    expect(nameProblem("1abc", [])).toBe("invalid");
    expect(nameProblem("has space", [])).toBe("invalid");
    expect(nameProblem("Maven-2-Default", ["maven-2-default"])).toBe("duplicate");
    expect(nameProblem("team.v2_x-y", [])).toBeUndefined();
    expect(copyName("a", ["a", "a-copy", "a-copy-2"])).toBe("a-copy-3");
    expect(patternProblem("", "", "")).toBe("required");
    expect(patternProblem("[module]/[baseRev].[ext]", "", "")).toBe("missingTokens");
    expect(patternProblem("[org]/[module]/[baseRev](-[classifier].[ext]", "", "")).toBe("unbalanced");
    expect(patternProblem("[org]/[module]/[baseRev])", "", "")).toBe("unbalanced");
    expect(patternProblem("[org]/[module]/[baseRev]-[x<(>]", "", "")).toBe("invalid");
    expect(patternProblem("[org]/[module]/[baseRev] [", "", "")).toBe("invalid");
    expect(patternProblem(TEAM.artifactPathPattern, "", "")).toBeUndefined();
  });

  it("builds merge patches that remove what is gone", () => {
    expect(layoutPatch({ ...TEAM, name: " team-v2 " }, "team-builds")).toEqual({
      repoLayouts: {
        "team-builds": null,
        "team-v2": {
          artifactPathPattern: TEAM.artifactPathPattern,
          distinctiveDescriptorPathPattern: false,
          descriptorPathPattern: "",
          folderIntegrationRevisionRegExp: "nightly",
          fileIntegrationRevisionRegExp: "[0-9]{8}",
        },
      },
    });
    const stored = state.propertySets[0];
    const next = {
      ...stored,
      properties: [{ ...stored.properties[0], predefinedValues: stored.properties[0].predefinedValues.filter((v) => v.value !== "rc") }],
    };
    expect(propertySetPatch(next, stored)).toEqual({
      propertySets: {
        release: {
          visible: true,
          properties: {
            channel: null,
            status: { closedPredefinedValues: true, multipleChoice: false, predefinedValues: { rc: null, dev: { defaultValue: true }, released: { defaultValue: false } } },
          },
        },
      },
    });
    // A renamed set is written whole under its new name.
    expect(Object.keys((propertySetPatch({ ...stored, name: "rel" }, stored).propertySets as object) ?? {})).toEqual(["release", "rel"]);
    expect(packageSettingsPatch({ rpm: { sha256Repomd: true } }, { rpm: { sha256Repomd: true } })).toBeUndefined();
    expect(packageSettingsPatch({}, { npm: { strictLayout: false } })).toEqual({ packageSettings: { npm: { strictLayout: false } } });
    expect(switchValue({}, "npm", "strictLayout")).toBe(true);
  });

  it("checks property definitions", () => {
    const p = { name: "status", closedPredefinedValues: true, multipleChoice: true, predefinedValues: [{ value: "a", defaultValue: true }, { value: "b", defaultValue: true }] };
    expect(propertyProblems(p, [])).toEqual({ name: undefined });
    const single = withKind(p, "single");
    expect(single.predefinedValues.map((v) => v.defaultValue)).toEqual([true, false]);
    expect(propertyProblems({ ...single, predefinedValues: p.predefinedValues }, [])).toMatchObject({ defaults: "tooMany" });
    expect(propertyProblems({ ...p, predefinedValues: [] }, ["Status"])).toEqual({ name: "duplicate", values: "required" });
    expect(propertyProblems({ ...p, predefinedValues: [{ value: "a", defaultValue: false }, { value: " a ", defaultValue: false }] }, [])).toMatchObject({ values: "duplicate" });
    expect(propertyProblems({ ...p, predefinedValues: [{ value: " ", defaultValue: false }] }, [])).toMatchObject({ values: "blank" });
    expect(propertyProblems(withKind({ ...p, predefinedValues: [] }, "any"), [])).toEqual({ name: undefined });
  });
});

describe("Settings overview", () => {
  it("links to the settings pages", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/settings");
    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    await user.click(screen.getByRole("link", { name: "Property sets" }));
    expect(router.state.location.pathname).toBe("/admin/settings/property-sets");
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    for (const path of ["/admin/settings", "/admin/settings/layouts", "/admin/settings/property-sets/release", "/admin/settings/packages"]) {
      const { unmount } = renderApp(path);
      expect(await screen.findByText("Administrators only")).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /New layout|Save/ })).not.toBeInTheDocument();
      unmount();
    }
  });
});

describe("Repository layouts", () => {
  it("lists the layouts with their patterns and filters them", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/layouts");
    expect(await screen.findByRole("heading", { level: 1, name: "Repository layouts" })).toBeInTheDocument();
    const all = await rows();
    expect(all.map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual([
      "gradle-defaultBuilt-in",
      "maven-2-defaultBuilt-in",
      "npm-defaultBuilt-in",
      "simple-defaultBuilt-in",
      "team-buildsCustom",
    ]);
    expect(all[1]).toHaveTextContent("Descriptor: [orgPath]/[module]");
    // Built-in layouts cannot be removed.
    expect(screen.queryByRole("button", { name: "Remove layout maven-2-default" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Remove layout team-builds" })).toBeInTheDocument();
    await user.type(screen.getByPlaceholderText("Filter layouts"), "tgz");
    await waitFor(async () => expect(await rows()).toHaveLength(1));
    expect(screen.getByText("1 of 5")).toBeInTheDocument();
  });

  it("creates a layout after checking it, and tests a path in the editor", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/layouts");
    await user.click(await screen.findByRole("button", { name: "New layout" }));
    const dialog = await screen.findByRole("dialog", { name: "New layout" });
    const pattern = within(dialog).getByRole("textbox", { name: "Artifact path pattern" });
    await fill(user, pattern, "[module]/[baseRev].[ext]");
    await user.click(within(dialog).getByRole("button", { name: "Create layout" }));
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    expect(within(dialog).getByText("The pattern needs [org] or [orgPath], [module] and [baseRev].")).toBeInTheDocument();
    expect(within(dialog).getByText("Fix the marked fields first.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);

    await user.type(within(dialog).getByRole("textbox", { name: "Layout name" }), "maven-2-default");
    expect(within(dialog).getByText("This name is already used.")).toBeInTheDocument();
    await fill(user, within(dialog).getByRole("textbox", { name: "Layout name" }), "tools");
    await fill(user, pattern, "[org]/[module]/[baseRev]/[module]-[baseRev](-[fileItegRev]).[ext]");
    await fill(user, within(dialog).getByRole("textbox", { name: "File integration revision (regex)" }), "(");
    expect(within(dialog).getByText("This is not a valid regular expression.")).toBeInTheDocument();
    await fill(user, within(dialog).getByRole("textbox", { name: "File integration revision (regex)" }), "build\\d+");

    // Test the draft: Enter in the path field tests instead of submitting.
    const path = within(dialog).getByRole("textbox", { name: "Path in the repository" });
    await user.type(path, "acme/cli/3.0/cli-3.0-build7.zip{Enter}");
    const result = await within(dialog).findByRole("note");
    expect(result).toHaveTextContent("The path matches the artifact pattern");
    expect(result).toHaveTextContent("moduleclibaseRev3.0fileItegRevbuild7extzip");
    expect(result).toHaveTextContent("Integration revisionYes");
    await fill(user, path, "acme/cli/3.0/other-3.0.zip");
    await user.click(within(dialog).getByRole("button", { name: "Test" }));
    expect(await within(dialog).findByRole("note")).toHaveTextContent("The path does not match this layout");
    expect(state.configPatches).toEqual([]);

    await user.click(within(dialog).getByRole("switch", { name: "Separate descriptor path" }));
    await user.click(within(dialog).getByRole("button", { name: "Create layout" }));
    expect(within(dialog).getByText("Enter a pattern.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("switch", { name: "Separate descriptor path" }));
    await user.click(within(dialog).getByRole("button", { name: "Create layout" }));

    expect(await screen.findByText("Layout tools created.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(state.configPatches).toEqual([
      {
        repoLayouts: {
          tools: {
            artifactPathPattern: "[org]/[module]/[baseRev]/[module]-[baseRev](-[fileItegRev]).[ext]",
            distinctiveDescriptorPathPattern: false,
            descriptorPathPattern: "",
            folderIntegrationRevisionRegExp: "SNAPSHOT",
            fileIntegrationRevisionRegExp: "build\\d+",
          },
        },
      },
    ]);
    expect(await screen.findByRole("cell", { name: "toolsCustom" })).toBeInTheDocument();
  });

  it("edits a built-in layout without renaming it, and renames a custom one", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/layouts");
    await user.click(await screen.findByRole("button", { name: "Edit layout npm-default" }));
    let dialog = await screen.findByRole("dialog", { name: "Edit npm-default" });
    expect(within(dialog).getByRole("textbox", { name: "Layout name" })).toHaveAttribute("readonly");
    await fill(user, within(dialog).getByRole("textbox", { name: "Folder integration revision (regex)" }), "next");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Layout npm-default saved.")).toBeInTheDocument();
    expect(state.layouts.find((l) => l.name === "npm-default")?.folderIntegrationRevisionRegExp).toBe("next");

    await user.click(screen.getByRole("button", { name: "Edit layout team-builds" }));
    dialog = await screen.findByRole("dialog", { name: "Edit team-builds" });
    await fill(user, within(dialog).getByRole("textbox", { name: "Layout name" }), "team-v2");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Layout team-v2 saved.")).toBeInTheDocument();
    expect(state.configPatches[1]).toMatchObject({ repoLayouts: { "team-builds": null, "team-v2": { folderIntegrationRevisionRegExp: "nightly" } } });
    expect(state.layouts.map((l) => l.name)).toContain("team-v2");
    expect(state.layouts.map((l) => l.name)).not.toContain("team-builds");
  });

  it("duplicates a layout under a free name", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/layouts");
    await user.click(await screen.findByRole("button", { name: "Duplicate layout maven-2-default" }));
    const dialog = await screen.findByRole("dialog", { name: "Duplicate maven-2-default" });
    expect(within(dialog).getByRole("textbox", { name: "Layout name" })).toHaveValue("maven-2-default-copy");
    expect(within(dialog).getByRole("switch", { name: "Separate descriptor path" })).toBeChecked();
    await user.click(within(dialog).getByRole("button", { name: "Create layout" }));
    expect(await screen.findByText("Layout maven-2-default-copy created.")).toBeInTheDocument();
    expect(state.layouts.find((l) => l.name === "maven-2-default-copy")).toMatchObject({ distinctiveDescriptorPathPattern: true, descriptorPathPattern: MAVEN.descriptorPathPattern });
  });

  it("removes a custom layout, and shows the refusal while a repository uses it", async () => {
    const user = userEvent.setup();
    state.repos.find((r) => r.key === "helm-local")!.repoLayoutRef = "team-builds";
    renderApp("/admin/settings/layouts");
    await user.click(await screen.findByRole("button", { name: "Remove layout team-builds" }));
    let confirm = await screen.findByRole("alertdialog", { name: "Remove layout team-builds?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("Layout 'team-builds' is used by: helm-local");
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));

    delete state.repos.find((r) => r.key === "helm-local")!.repoLayoutRef;
    await user.click(screen.getByRole("button", { name: "Remove layout team-builds" }));
    confirm = await screen.findByRole("alertdialog");
    expect(within(confirm).queryByRole("alert")).not.toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText("Layout team-builds removed.")).toBeInTheDocument();
    await waitFor(async () => expect(await rows()).toHaveLength(4));
  });

  it("shows loading, empty and error states", async () => {
    const user = userEvent.setup();
    state.layouts = [];
    const first = renderApp("/admin/settings/layouts");
    expect(screen.getByRole("status")).toHaveTextContent("Loading…");
    expect(await screen.findByText("No layouts")).toBeInTheDocument();
    first.unmount();

    let calls = 0;
    server.use(
      http.get("*/artifactory/api/system/configuration", () => (++calls === 1 ? HttpResponse.json({ errors: [{ status: 500, message: "Descriptor locked" }] }, { status: 500 }) : HttpResponse.text("<html>proxy</html>"))),
    );
    renderApp("/admin/settings/layouts");
    expect(await screen.findByRole("alert")).toHaveTextContent("Descriptor locked");
    expect(screen.queryByRole("button", { name: "New layout" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("The system configuration could not be read.")).toBeInTheDocument();
  });
});

describe("Property sets", () => {
  it("lists the sets with their properties", async () => {
    renderApp("/admin/settings/property-sets");
    const [ownership, release] = await rows();
    expect(ownership).toHaveTextContent("ownershipHiddenteam · Any value");
    expect(release).toHaveTextContent("releaseOfferedstatus · Single selectchannel · Multi select");
  });

  it("edits a set: changes, adds and removes properties, then saves them together", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/settings/property-sets");
    await user.click(await screen.findByRole("link", { name: "Edit property set release" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Property set release" })).toBeInTheDocument();
    const table = await screen.findByRole("table");
    expect(within(table).getByRole("list", { name: "Allowed values of status" })).toHaveTextContent("dev (Default)rcreleased");

    // Change status: drop "rc", make "released" the default (single select keeps one).
    await user.click(screen.getByRole("button", { name: "Edit property status" }));
    let dialog = await screen.findByRole("dialog", { name: "Edit property status" });
    await user.click(within(dialog).getByRole("button", { name: "Remove value rc" }));
    await user.click(within(dialog).getByRole("checkbox", { name: "released is a default" }));
    expect(within(dialog).getByRole("checkbox", { name: "dev is a default" })).not.toBeChecked();
    await user.click(within(dialog).getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("Property status changed; save the set to keep it.")).toBeInTheDocument();

    // Add a multi-select property, with a value added by Enter.
    await user.click(screen.getByRole("button", { name: "Add property" }));
    dialog = await screen.findByRole("dialog", { name: "Add property" });
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    expect(within(dialog).getByText("Add at least one allowed value.")).toBeInTheDocument();
    await user.type(within(dialog).getByRole("textbox", { name: "Property name" }), "status");
    expect(within(dialog).getByText("This name is already used.")).toBeInTheDocument();
    await fill(user, within(dialog).getByRole("textbox", { name: "Property name" }), "region");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Type" }), "multi");
    await user.type(within(dialog).getByRole("textbox", { name: "New value" }), "eu{Enter}");
    await user.type(within(dialog).getByRole("textbox", { name: "New value" }), "us");
    await user.click(within(dialog).getByRole("button", { name: "Add value" }));
    expect(within(dialog).getByRole("textbox", { name: "Value 2" })).toHaveValue("us");
    await user.click(within(dialog).getByRole("checkbox", { name: "eu is a default" }));
    await user.click(within(dialog).getByRole("checkbox", { name: "us is a default" }));
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(await screen.findByText("Property region added; save the set to keep it.")).toBeInTheDocument();

    // Remove channel.
    await user.click(screen.getByRole("button", { name: "Remove property channel" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText("Property channel removed; save the set to keep it.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);

    await user.click(screen.getByRole("switch", { name: "Offer in the properties editor" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Property set release saved.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/settings/property-sets");
    expect(state.configPatches).toEqual([
      {
        propertySets: {
          release: {
            visible: false,
            properties: {
              channel: null,
              status: { closedPredefinedValues: true, multipleChoice: false, predefinedValues: { rc: null, dev: { defaultValue: false }, released: { defaultValue: true } } },
              region: { closedPredefinedValues: true, multipleChoice: true, predefinedValues: { eu: { defaultValue: true }, us: { defaultValue: true } } },
            },
          },
        },
      },
    ]);
    expect(state.propertySets.find((s) => s.name === "release")).toEqual({
      name: "release",
      visible: false,
      properties: [
        { name: "status", closedPredefinedValues: true, multipleChoice: false, predefinedValues: [{ value: "dev", defaultValue: false }, { value: "released", defaultValue: true }] },
        { name: "region", closedPredefinedValues: true, multipleChoice: true, predefinedValues: [{ value: "eu", defaultValue: true }, { value: "us", defaultValue: true }] },
      ],
    });
  });

  it("creates a set with an any-value property and checks the name", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/property-sets");
    await user.click(await screen.findByRole("link", { name: "New property set" }));
    expect(await screen.findByRole("heading", { level: 1, name: "New property set" })).toBeInTheDocument();
    expect(screen.getByText("No properties yet.")).toBeInTheDocument();
    const name = screen.getByRole("textbox", { name: "Set name" });
    await user.click(screen.getByRole("button", { name: "Create property set" }));
    expect(screen.getByText("Enter a name.")).toBeInTheDocument();
    await user.type(name, "Release");
    expect(screen.getByText("This name is already used.")).toBeInTheDocument();
    await fill(user, name, "audit");
    await user.click(screen.getByRole("button", { name: "Add property" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("textbox", { name: "Property name" }), "ticket");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Type" }), "any");
    expect(within(dialog).queryByRole("group", { name: "Allowed values" })).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    await user.click(screen.getByRole("button", { name: "Create property set" }));
    expect(await screen.findByText("Property set audit created.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([
      { propertySets: { audit: { visible: true, properties: { ticket: { closedPredefinedValues: false, multipleChoice: false, predefinedValues: {} } } } } },
    ]);
  });

  it("removes a set", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/property-sets");
    await user.click(await screen.findByRole("button", { name: "Remove property set ownership" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Remove property set ownership?" })).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText("Property set ownership removed.")).toBeInTheDocument();
    await waitFor(async () => expect(await rows()).toHaveLength(1));
    expect(state.configPatches).toEqual([{ propertySets: { ownership: null } }]);
  });

  it("shows empty, not found and save error states", async () => {
    const user = userEvent.setup();
    state.propertySets = [];
    const first = renderApp("/admin/settings/property-sets");
    expect(await screen.findByText("No property sets")).toBeInTheDocument();
    first.unmount();

    const second = renderApp("/admin/settings/property-sets/gone");
    expect(await screen.findByText("Property set gone not found")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "Back to property sets" }).length).toBeGreaterThan(0);
    second.unmount();

    server.use(http.patch("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 400, message: "Bad property set" }] }, { status: 400 })));
    renderApp("/admin/settings/property-sets/new");
    await user.type(await screen.findByRole("textbox", { name: "Set name" }), "x");
    await user.click(screen.getByRole("button", { name: "Create property set" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Bad property set");
  });
});

describe("Package settings", () => {
  it("saves only the changed package switches", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/packages");
    const weak = await screen.findByRole("switch", { name: "Weak dependency tags" });
    expect(weak).not.toBeChecked();
    expect(screen.getByRole("switch", { name: "SHA-256 in repomd.xml" })).toBeChecked();
    // Not stored: the default applies.
    expect(screen.getByRole("switch", { name: "Strict package paths" })).toBeChecked();
    const save = screen.getByRole("button", { name: "Save package switches" });
    expect(save).toBeDisabled();
    await user.click(weak);
    await user.click(screen.getByRole("switch", { name: "Strict package paths" }));
    expect(screen.getAllByText("Unsaved changes")).toHaveLength(1);
    await user.click(save);
    expect(await screen.findByText("Package switches saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([{ packageSettings: { rpm: { weakDependencies: true }, npm: { strictLayout: false } } }]);
    await waitFor(() => expect(screen.getByRole("button", { name: "Save package switches" })).toBeDisabled());
    expect(screen.getByRole("switch", { name: "Weak dependency tags" })).toBeChecked();
  });

  it("configures and runs the Maven indexer", async () => {
    const user = userEvent.setup();
    renderApp("/admin/settings/packages");
    const enabled = await screen.findByRole("switch", { name: "Calculate the index on a schedule" });
    expect(enabled).toBeChecked();
    const cron = screen.getByRole("textbox", { name: "Indexing schedule (cron)" });
    expect(cron).toHaveValue("0 23 5 * * ?");
    expect(screen.getByText("Every day at 05:23")).toBeInTheDocument();
    const included = await screen.findByRole("group", { name: "Included repositories" });
    expect(within(included).getByRole("checkbox", { name: /libs-release-local/ })).toBeChecked();
    expect(within(included).queryByRole("checkbox", { name: /npm-remote/ })).not.toBeInTheDocument();
    await user.click(within(included).getByRole("checkbox", { name: /libs-virtual/ }));
    expect(within(included).getByText("2 included")).toBeInTheDocument();
    await fill(user, cron, "0 0 3 * *");
    await user.click(screen.getByRole("button", { name: "Save indexer" }));
    expect(screen.getByText(/Not a valid cron expression/)).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);
    await fill(user, cron, "0 0 3 * * ?");
    await user.click(screen.getByRole("button", { name: "Save indexer" }));
    expect(await screen.findByText("Maven indexer saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([{ indexer: { enabled: true, cronExp: "0 0 3 * * ?", includedRepositories: ["libs-release-local", "libs-virtual"] } }]);

    await user.click(await screen.findByRole("button", { name: "Run now" }));
    expect(await screen.findByText("Indexing started for 2 saved repositories.")).toBeInTheDocument();
    expect(state.indexerRuns).toEqual(["libs-release-local,libs-virtual"]);
  });

  it("restores the layout of a Hugging Face repository", async () => {
    const user = userEvent.setup();
    state.repos.push({ key: "models-local", rclass: "local", packageType: "huggingfaceml" });
    renderApp("/admin/settings/packages");
    const select = await screen.findByRole("combobox", { name: "Repository" });
    expect(select).toHaveValue("models-local");
    await user.click(screen.getByRole("button", { name: "Restore layout" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Restore the layout of models-local?" })).getByRole("button", { name: "Restore layout" }));
    expect(await screen.findByText("The layout of 'models-local' was restored from its snapshot")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Restore layout" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Restore layout" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("No layout snapshot left for 'models-local'");
  });

  it("says when there is nothing to restore, and shows the configuration error", async () => {
    server.use(http.get("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 503, message: "Unavailable" }] }, { status: 503 })));
    renderApp("/admin/settings/packages");
    expect(await screen.findByText("There are no Hugging Face repositories.")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Unavailable");
    expect(screen.queryByRole("button", { name: "Save indexer" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/settings/packages", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Pakketinstellingen" })).toBeInTheDocument();
    expect(await screen.findByRole("switch", { name: "Zwakke afhankelijkheden" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Indexer opslaan" })).toBeDisabled();
  });
});
