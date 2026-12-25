import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  cronProblem,
  describeCron,
  filterRows,
  replicationBody,
  replicationRows,
  sortRows,
  statusFor,
  statusTone,
  targetUrlProblem,
  timeoutProblem,
  withReplicationDefaults,
} from "./replicationModel";

const DR = "https://arsenal-dr.example.test/artifactory/libs-release-local";
const NEW = "https://arsenal-eu.example.test/artifactory/libs-release-local";
const LOCAL = "/admin/repositories/local/libs-release-local/edit?tab=replications";
const REMOTE = "/admin/repositories/remote/npm-remote/edit?tab=replications";
const repo = (key: string) => state.repos.find((r) => r.key === key)!;
const targets = async () => {
  const table = await screen.findByRole("table");
  return within(table).getAllByRole("row").slice(1);
};

describe("replication model", () => {
  it("validates and reads cron expressions", () => {
    expect(cronProblem("")).toBe("required");
    expect(cronProblem("0 0 2 * *")).toBe("invalid");
    expect(cronProblem("0 0 25 * * ?")).toBe("invalid");
    expect(cronProblem("0 0 2 ? * ?")).toBe("invalid");
    expect(cronProblem("0 ? 2 * * *")).toBe("invalid");
    expect(cronProblem("0 0 2 * * ? 2027")).toBeUndefined();
    expect(describeCron("0 0 2 * * ?")).toEqual({ key: "repl.cron.daily", vars: { time: "02:00" } });
    expect(describeCron("0 0/15 * * * ?")).toEqual({ key: "repl.cron.minutes", vars: { n: 15 } });
    expect(describeCron("0 * * * * ?")).toEqual({ key: "repl.cron.minutes", vars: { n: 1 } });
    expect(describeCron("0 5 0/6 * * ?")).toEqual({ key: "repl.cron.hours", vars: { n: 6, minute: "05" } });
    expect(describeCron("0 5 * * * ?")).toEqual({ key: "repl.cron.hours", vars: { n: 1, minute: "05" } });
    expect(describeCron("0 30 1 ? * mon-fri")).toEqual({ key: "repl.cron.weekly", vars: { days: "MON-FRI", time: "01:30" } });
    expect(describeCron("0 0 3 1 * ?")).toEqual({ key: "repl.cron.monthly", vars: { day: 1, time: "03:00" } });
    expect(describeCron("0 0 3 L * ?").key).toBe("repl.cron.custom");
    expect(describeCron("0 0 3 * 1 ?").key).toBe("repl.cron.custom");
    expect(describeCron("0 0 3 * * ? 2027").key).toBe("repl.cron.custom");
    expect(describeCron("nope").key).toBe("repl.cron.invalid");
  });

  it("checks target URLs and timeouts", () => {
    expect(targetUrlProblem(" ", [])).toBe("required");
    expect(targetUrlProblem("ftp://x/y", [])).toBe("invalid");
    expect(targetUrlProblem("not a url", [])).toBe("invalid");
    expect(targetUrlProblem(`${DR}/`, [DR])).toBe("duplicate");
    expect(targetUrlProblem(NEW, [DR])).toBeUndefined();
    expect(timeoutProblem("15000")).toBe(false);
    expect(timeoutProblem("0")).toBe(true);
    expect(timeoutProblem("1.5")).toBe(true);
  });

  it("fills defaults without the password and builds the body", () => {
    const push = withReplicationDefaults({ url: DR, password: "secret" }, "push");
    expect(push).toMatchObject({ url: DR, cronExp: "0 0 2 * * ?", enabled: true, socketTimeoutMillis: 15000, syncStatistics: false });
    expect(push).not.toHaveProperty("password");
    expect(withReplicationDefaults({}, "pull")).not.toHaveProperty("url");
    expect(replicationBody({ url: DR, password: "", username: "", pathPrefix: "" }, "k")).toEqual({ url: DR, repoKey: "k" });
    expect(replicationBody({ url: DR, password: "p" }, "k")).toEqual({ url: DR, password: "p", repoKey: "k" });
  });

  it("maps states and picks the status of a target", () => {
    expect(statusTone("ok")).toBe("success");
    expect(statusTone("failure")).toBe("critical");
    expect(statusTone("incomplete")).toBe("warning");
    expect(statusTone("inprogress")).toBe("info");
    expect(statusTone(undefined)).toBe("neutral");
    const s = { status: "failure", lastCompleted: "a", targets: [{ url: DR, status: "ok", lastCompleted: "b" }] };
    expect(statusFor(s, `${DR}/`)).toEqual({ status: "ok", lastCompleted: "b" });
    expect(statusFor(s, NEW)).toEqual({ status: "failure", lastCompleted: "a" });
    expect(statusFor(undefined)).toEqual({});
  });

  it("flattens, filters and sorts the overview rows", () => {
    const rows = replicationRows(
      [
        { key: "a-local", rclass: "local" },
        { key: "b-remote", rclass: "remote", url: "https://up.example" },
        { key: "c-virtual", rclass: "virtual" },
        { key: "d-local", rclass: "local" },
      ],
      {
        "a-local": [{ url: "https://x/artifactory/a-copy", cronExp: "0 0 2 * * ?" }, { url: "https://y/artifactory/a-other", enabled: false }],
        "b-remote": [{ cronExp: "0 0 0/6 * * ?" }],
        "c-virtual": [{ url: "https://z/artifactory/c" }],
      },
      { "a-local": { status: "failure", targets: [{ url: "https://x/artifactory/a-copy", status: "ok" }] } },
    );
    expect(rows.map((r) => [r.source, r.direction, r.target, r.url, r.cronExp, r.enabled, r.status])).toEqual([
      ["a-local", "push", "a-copy", "https://x/artifactory/a-copy", "0 0 2 * * ?", true, "ok"],
      ["a-local", "push", "a-other", "https://y/artifactory/a-other", "0 0 2 * * ?", false, "failure"],
      ["b-remote", "pull", "", "https://up.example", "0 0 0/6 * * ?", true, undefined],
    ]);
    expect(sortRows(rows).map((r) => r.target)).toEqual(["a-other", "", "a-copy"]);
    expect(filterRows(rows, { q: "UP.example" }).map((r) => r.source)).toEqual(["b-remote"]);
    expect(filterRows(rows, { target: "a-copy" })).toHaveLength(1);
    expect(filterRows(rows, { direction: "pull", source: "b-remote" })).toHaveLength(1);
    expect(filterRows(rows, { status: "never_run" }).map((r) => r.source)).toEqual(["b-remote"]);
    expect(filterRows(rows, { status: "failure" }).map((r) => r.target)).toEqual(["a-other"]);
  });
});

describe("Replications tab of a local repository", () => {
  it("shows the shared schedule and the targets with their last run", async () => {
    renderApp(LOCAL);
    expect(await screen.findByRole("tab", { name: "Replications" })).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByRole("textbox", { name: "Cron expression" })).toHaveValue("0 0 2 * * ?");
    expect(screen.getByText("Every day at 02:00")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Event replication" })).toBeChecked();
    const [row] = await targets();
    expect(row).toHaveTextContent(DR);
    expect(row).toHaveTextContent("replicator");
    expect(within(row).queryByText("Deletes")).not.toBeInTheDocument();
    expect(within(row).getByText("Enabled")).toBeInTheDocument();
    expect(await within(row).findByText("Succeeded")).toBeInTheDocument();
  });

  it("adds a target after checking its URL, without saving the repository form", async () => {
    const user = userEvent.setup();
    renderApp(LOCAL);
    await user.click(await screen.findByRole("button", { name: "Add target" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a replication target" });
    const url = within(dialog).getByRole("textbox", { name: "Target repository URL" });
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(within(dialog).getByText("Enter the URL of the target repository.")).toBeInTheDocument();
    await user.type(url, DR);
    expect(within(dialog).getByText("This repository already replicates to that URL.")).toBeInTheDocument();
    await user.clear(url);
    await user.type(url, "nope");
    expect(within(dialog).getByText("Enter an http or https URL.")).toBeInTheDocument();
    await user.clear(url);
    await user.type(url, NEW);
    await user.type(within(dialog).getByLabelText("Username"), "eu-bot");
    await user.type(within(dialog).getByLabelText("Password or token"), "s3cret");
    expect(within(dialog).queryByRole("switch", { name: "Sync deletes" })).not.toBeInTheDocument();
    expect(within(dialog).getByText(/External file replication/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(await screen.findByText(`Replication target ${NEW} added.`)).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(async () => expect(await targets()).toHaveLength(2));
    const added = repo("libs-release-local").replications!.find((r) => r.url === NEW)!;
    expect(added).toMatchObject({ username: "eu-bot", password: "s3cret", syncDeletes: false, syncProperties: false, cronExp: "0 0 2 * * ?", enableEventReplication: true });
    expect(state.replicationCalls).toEqual(["create:libs-release-local"]);
    // The dialog's submit did not reach the repository editor's form.
    expect(screen.queryByText(/Changes to libs-release-local saved/)).not.toBeInTheDocument();
  });

  it("shows the server's refusal inside the dialog", async () => {
    const user = userEvent.setup();
    renderApp(LOCAL);
    await user.click(await screen.findByRole("button", { name: "Add target" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("textbox", { name: "Target repository URL" }), "https://unreachable.example/artifactory/x");
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Could not connect to https://unreachable.example/artifactory/x");
  });

  it("edits a target and keeps the stored password", async () => {
    const user = userEvent.setup();
    repo("libs-release-local").replications![0].password = "stored";
    renderApp(LOCAL);
    await user.click(await screen.findByRole("button", { name: `Edit the replication ${DR}` }));

    const dialog = await screen.findByRole("dialog", { name: "Edit the replication target" });
    expect(within(dialog).getByRole("textbox", { name: "Target repository URL" })).toHaveAttribute("readonly");
    expect(within(dialog).getByLabelText("Password or token")).toHaveValue("");
    const timeout = within(dialog).getByRole("textbox", { name: "Socket timeout (ms)" });
    await user.clear(timeout);
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText("Enter a whole number of milliseconds, at least 1.")).toBeInTheDocument();
    await user.type(timeout, "60000");
    await user.click(within(dialog).getByRole("switch", { name: "Enabled" }));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText(`Replication target ${DR} saved.`)).toBeInTheDocument();
    expect(repo("libs-release-local").replications![0]).toMatchObject({ enabled: false, socketTimeoutMillis: 60000, password: "stored" });
    const [row] = await targets();
    expect(await within(row).findByText("Disabled")).toBeInTheDocument();
  });

  it("saves the schedule for every target", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/debian-local/edit?tab=replications");
    const cron = await screen.findByRole("textbox", { name: "Cron expression" });
    expect(screen.getByText("On MON-FRI at 01:30")).toBeInTheDocument();
    const save = screen.getByRole("button", { name: "Save schedule" });
    expect(save).toBeDisabled();
    await user.clear(cron);
    await user.type(cron, "0 0 2 * *");
    expect(screen.getByText(/Not a valid cron expression/)).toBeInTheDocument();
    expect(save).toBeDisabled();
    await user.clear(cron);
    await user.type(cron, "0 0/15 * * * ?");
    expect(screen.getByText("Every 15 minute(s)")).toBeInTheDocument();
    await user.click(save);
    expect(await screen.findByText("Schedule of debian-local saved.")).toBeInTheDocument();
    expect(repo("debian-local").replications!.map((r) => r.cronExp)).toEqual(["0 0/15 * * * ?", "0 0/15 * * * ?"]);
    expect(state.replicationCalls).toEqual(["multiple:debian-local"]);
  });

  it("runs now and removes a target after confirmation", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/debian-local/edit?tab=replications");
    const rows = await targets();
    expect(await within(rows[1]).findByText("Failed")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Run now" }));
    expect(await screen.findByText("Replication of debian-local started.")).toBeInTheDocument();
    await waitFor(() => expect(within(rows[1]).getByText("Running")).toBeInTheDocument());
    const us = "https://arsenal-us.example.test/artifactory/debian-mirror";
    await user.click(screen.getByRole("button", { name: `Remove the replication ${us}` }));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove this replication target?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText(`Replication target ${us} removed.`)).toBeInTheDocument();
    await waitFor(async () => expect(await targets()).toHaveLength(1));
    expect(state.replicationCalls).toEqual(["run:debian-local", `delete:debian-local:${us}`]);
  });

  it("says when push replications are blocked and shows the refused run", async () => {
    const user = userEvent.setup();
    state.replicationBlock.blockPushReplications = true;
    renderApp(LOCAL);
    expect(await screen.findByRole("note")).toHaveTextContent("Push replications are blocked on this site");
    await user.click(screen.getByRole("button", { name: "Run now" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Push replications are blocked on this site");
  });

  it("starts empty on a local repository without targets and adds the first one", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/pypi-local/edit?tab=replications");
    expect(await screen.findByText("No replication targets")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Cron expression" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Run now" })).toBeDisabled();
    const adds = screen.getAllByRole("button", { name: "Add target" });
    await user.click(adds[adds.length - 1]);
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("textbox", { name: "Target repository URL" }), "https://dr.example/artifactory/pypi-local");
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(await screen.findByRole("textbox", { name: "Cron expression" })).toHaveValue("0 0 2 * * ?");
    expect(repo("pypi-local").replications).toHaveLength(1);
  });

  it("shows an error with retry when the replications cannot be read", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(
      http.get("*/artifactory/api/replications/:key", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Replication store offline" }] }, { status: 500 }) : undefined,
      ),
    );
    renderApp(LOCAL);
    expect(await screen.findByRole("alert")).toHaveTextContent("Replication store offline");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("Every day at 02:00")).toBeInTheDocument();
  });
});

describe("Replications tab of a remote repository", () => {
  it("edits and removes the pull replication, then sets it up again", async () => {
    const user = userEvent.setup();
    renderApp(REMOTE);
    const [row] = await targets();
    expect(row).toHaveTextContent("Every 6 hour(s) at minute 00");
    expect(screen.getByText(/copies the content of its upstream https:\/\/registry\.npmjs\.org/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Set up pull replication" })).not.toBeInTheDocument();
    expect(await within(row).findByText("Succeeded")).toBeInTheDocument();

    await user.click(within(row).getByRole("button", { name: "Edit the replication npm-remote" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit the pull replication" });
    const cron = within(dialog).getByRole("textbox", { name: "Cron expression" });
    await user.clear(cron);
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText("Enter a cron expression.")).toBeInTheDocument();
    await user.type(cron, "0 0 3 1 * ?");
    expect(within(dialog).getByText("On day 1 of every month at 03:00")).toBeInTheDocument();
    expect(within(dialog).queryByRole("switch", { name: "Event replication" })).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Pull replication of npm-remote saved.")).toBeInTheDocument();
    expect(repo("npm-remote").replications![0]).toMatchObject({ cronExp: "0 0 3 1 * ?", enableEventReplication: false });
    expect(repo("npm-remote").replications![0]).not.toHaveProperty("url");

    await user.click(screen.getByRole("button", { name: "Remove the replication npm-remote" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Remove the pull replication?" })).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText("No pull replication")).toBeInTheDocument();
    expect(state.replicationCalls).toEqual(["update:npm-remote", "delete:npm-remote"]);

    const setups = screen.getAllByRole("button", { name: "Set up pull replication" });
    await user.click(setups[0]);
    const add = await screen.findByRole("dialog", { name: "Set up pull replication" });
    expect(within(add).getByRole("textbox", { name: "Cron expression" })).toHaveValue("0 0 2 * * ?");
    await user.click(within(add).getByRole("button", { name: "Add" }));
    expect(await screen.findByText("Pull replication of npm-remote set up.")).toBeInTheDocument();
    expect(repo("npm-remote").replications).toHaveLength(1);
  });

  it("is not offered on virtual or federated repositories", async () => {
    renderApp("/admin/repositories/federated/libs-federated/edit?tab=replications");
    expect(await screen.findByRole("tab", { name: "Federation" })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByRole("tab", { name: "Replications" })).not.toBeInTheDocument();
  });
});

describe("replications overview", () => {
  const rows = async () => {
    const section = await screen.findByRole("region", { name: "Replications" });
    const table = await within(section).findByRole("table");
    return within(table).getAllByRole("row").slice(1);
  };

  it("is in the admin navigation and lists every replication, worst first", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories");
    await user.click(await screen.findByRole("button", { name: "Replications" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/replications"));
    expect(await screen.findByRole("heading", { name: "Replications", level: 1 })).toBeInTheDocument();
    await waitFor(async () => expect(within((await rows())[0]).getByText("Failed")).toBeInTheDocument());
    const list = await rows();
    expect(list.map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual([
      "debian-local",
      "debian-local",
      "libs-release-local",
      "npm-remote",
    ]);
    expect(list[0]).toHaveTextContent("debian-mirror");
    expect(list[0]).toHaveTextContent("Disabled");
    expect(list[0]).toHaveTextContent("On MON-FRI at 01:30");
    expect(list[3]).toHaveTextContent("Pull");
    expect(list[3]).toHaveTextContent("https://registry.npmjs.org");
    expect(within(list[3]).getByRole("link", { name: "npm-remote" })).toHaveAttribute("href", "/admin/repositories/remote/npm-remote/edit?tab=replications");
    expect(screen.getByText("4 of 4")).toBeInTheDocument();
  });

  it("filters by source, target, direction and status from the URL, and runs a replication", async () => {
    const user = userEvent.setup();
    renderApp("/admin/replications?target=debian-mirror");
    await waitFor(async () => expect(await rows()).toHaveLength(1));
    expect(screen.getByText("1 of 4")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Run the replications of debian-local now" }));
    expect(await screen.findByText("Replication of debian-local started.")).toBeInTheDocument();
    expect(state.replicationCalls).toEqual(["run:debian-local"]);
  });

  it("filters by direction and shows a no-match state", async () => {
    renderApp("/admin/replications?direction=pull&source=libs-release-local");
    expect(await screen.findByText("No replication matches the filters.")).toBeInTheDocument();
  });

  it("blocks and unblocks push replications for the whole site", async () => {
    const user = userEvent.setup();
    renderApp("/admin/replications");
    const push = await screen.findByRole("group", { name: "Push replications" });
    expect(await within(push).findByText("Running")).toBeInTheDocument();
    await user.click(within(push).getByRole("button", { name: "Block push replications" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Block push replications" });
    await user.click(within(confirm).getByRole("button", { name: "Block push replications" }));
    expect(await screen.findByText("Push replications blocked.")).toBeInTheDocument();
    expect(await within(push).findByText("Blocked")).toBeInTheDocument();
    expect(state.replicationBlock).toEqual({ blockPushReplications: true, blockPullReplications: false });
    await user.click(within(push).getByRole("button", { name: "Unblock push replications" }));
    expect(await screen.findByText("Push replications unblocked.")).toBeInTheDocument();
    expect(state.replicationCalls).toEqual(["block:push", "unblock:push"]);
    expect(within(screen.getByRole("group", { name: "Pull replications" })).getByText("Running")).toBeInTheDocument();
  });

  it("is empty for a project without replications", async () => {
    renderApp("/admin/replications?project=beta");
    expect(await screen.findByText("No replications")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open repositories" })).toHaveAttribute("href", "/admin/repositories?project=beta");
  });

  it("reports repositories whose replications cannot be read, and the list error", async () => {
    server.use(
      http.get("*/artifactory/api/replications/debian-local", () =>
        HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }),
      ),
    );
    renderApp("/admin/replications");
    expect(await screen.findByText("The replications of 1 repositories could not be read")).toBeInTheDocument();
    expect((await rows()).map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual(["libs-release-local", "npm-remote"]);
  });

  it("shows the repository list error with retry", async () => {
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json({ errors: [{ status: 500, message: "List failed" }] }, { status: 500 })));
    renderApp("/admin/replications");
    expect(await screen.findByText("List failed")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/replications");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Block push replications" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Replications" })).not.toBeInTheDocument();
  });

  it("shows Dutch labels", async () => {
    renderApp("/admin/replications", "nl");
    expect(await screen.findByRole("heading", { name: "Replicaties", level: 1 })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Push-replicaties blokkeren" })).toBeInTheDocument();
    expect(await screen.findByText("Elke dag om 02:00")).toBeInTheDocument();
  });
});
