import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import type { Subscription } from "../api/transfers";
import { server } from "../mocks/server";
import { seedTransfers, transfersState } from "../mocks/transfers";
import { renderApp } from "../test/render";

const page = "/admin/monitoring/transfers";
const [archive, home] = seedTransfers().peers;
const peers = "*/api/v1/peers";
const repo = { id: "hosted", key: "docker-local", repo_type: "local", format: "docker" };
const change = (field: HTMLElement, value: string) => fireEvent.change(field, { target: { value } });

describe("replication settings", () => {
  it("only sends the destination key over HTTPS, hides server errors and selects the new peer", async () => {
    const user = userEvent.setup();
    const attempts: unknown[] = [];
    transfersState.live.peers = [];
    server.use(
      http.post(peers, async ({ request }) => {
        attempts.push(await request.json());
        if (attempts.length === 1) return HttpResponse.json({ message: "do not show this key: dummy-key" }, { status: 400 });
        transfersState.live.peers = [home];
        return HttpResponse.json({ id: home.id });
      }),
      http.get(peers + "/" + home.id + "/repositories", () => HttpResponse.json([])),
      http.get("*/api/v1/repositories", () => HttpResponse.json({ items: [repo], pagination: { total: 1 } })),
    );
    renderApp(page, "nl");
    await user.click(await screen.findByText("Servers en replicatieabonnementen"));
    const address = await screen.findByLabelText("HTTPS URL");
    const key = screen.getByLabelText("API-sleutel van doelserver");
    expect(key).toHaveAttribute("type", "password");
    change(screen.getByLabelText("Naam"), " homelab ");
    change(key, "dummy-key");
    const submit = screen.getByRole("button", { name: "Server toevoegen" });
    for (const invalid of ["http://home.example.test", "https://user@home.example.test", home.endpoint_url + "?key=foo"]) {
      change(address, invalid);
      await user.click(submit);
      expect(await screen.findByText(/Koppelen mislukt/)).toBeInTheDocument();
    }
    expect(attempts).toEqual([]);
    change(address, home.endpoint_url + "/");
    await user.click(submit);
    expect(await screen.findByText(/Koppelen mislukt/)).toBeInTheDocument();
    expect(screen.queryByText(/dummy-key/)).toBeNull();
    expect(attempts).toEqual([{ name: home.name, endpoint_url: home.endpoint_url, api_key: "dummy-key" }]);
    await user.click(submit);
    expect(await screen.findByRole("option", { name: repo.key })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Doelserver" })).toHaveValue(home.id);
    expect(key).toHaveValue("");
    expect(screen.queryByText(/Koppelen mislukt/)).toBeNull();
  });

  it("pages and sorts local repositories, preserves a disabled filter, queues a mirror and turns it off", async () => {
    const user = userEvent.setup();
    const pages: string[] = [];
    const saves: unknown[] = [];
    const filter = { include_patterns: ["^release/"] };
    const route = peers + "/" + archive.id + "/repositories";
    let current: Subscription = {
      repository_id: repo.id,
      effective: "inactive",
      replication_mode: "none",
      replication_filter: filter,
      replication_schedule: null,
      last_replicated_at: null,
    };
    server.use(
      http.get("*/api/v1/repositories", ({ request }) => {
        const { searchParams } = new URL(request.url);
        pages.push(searchParams.toString());
        const first = [
          { ...repo, id: "z", key: "z-last" },
          { ...repo, id: "proxy", key: "proxy", repo_type: "remote" },
        ];
        return HttpResponse.json({ items: searchParams.get("page") === "1" ? first : [repo], pagination: { total: 3 } });
      }),
      http.get(route, ({ request }) =>
        HttpResponse.json(
          new URL(request.url).searchParams.get("include_disabled") === "true" || current.effective === "active" ? [current] : [],
        ),
      ),
      http.post(route, async ({ request }) => {
        const body = (await request.json()) as Subscription & { sync_enabled: boolean };
        saves.push(body);
        current = { ...current, ...body, effective: body.sync_enabled ? "active" : "inactive" };
        return new HttpResponse(null, { status: 200 });
      }),
      http.post(route + "/" + repo.id + "/sync", () => HttpResponse.json({ tasks_queued: 3 })),
      http.get(peers + "/" + home.id + "/repositories", () => HttpResponse.json([])),
    );
    renderApp(page);
    const summary = await screen.findByText("Servers and replication subscriptions");
    expect(pages).toEqual([]);
    await user.click(summary);
    await screen.findByRole("option", { name: repo.key });
    const repository = screen.getByRole("combobox", { name: "Repository" });
    expect(
      within(repository)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["—", repo.key, "z-last"]);
    expect(pages).toEqual(["page=1&per_page=100", "page=2&per_page=100"]);
    await user.selectOptions(repository, repo.id);
    const mode = await screen.findByRole("combobox", { name: "Replication mode" });
    const save = screen.getByRole("button", { name: "Save subscription" });
    const queue = screen.getByRole("button", { name: "Queue missing files" });
    expect(mode).toHaveValue("none");
    expect(queue).toBeDisabled();
    await user.selectOptions(mode, "mirror");
    const cron = screen.getByLabelText("Cron (UTC)");
    change(cron, "  ");
    expect(save).toBeDisabled();
    change(cron, " 30 3 * * * ");
    await user.click(save);
    await screen.findByRole("option", { name: repo.key + " ✓" });
    expect(saves[0]).toEqual({
      repository_id: repo.id,
      replication_mode: "mirror",
      replication_schedule: "30 3 * * *",
      replication_filter: filter,
      sync_enabled: true,
    });
    await waitFor(() => expect(queue).toBeEnabled());
    await user.click(queue);
    expect(await screen.findByText("3 tasks queued")).toBeInTheDocument();
    await user.selectOptions(mode, "none");
    expect(screen.queryByLabelText("Cron (UTC)")).toBeNull();
    await user.click(save);
    await screen.findByRole("option", { name: repo.key });
    expect(saves[1]).toEqual({
      repository_id: repo.id,
      replication_mode: "none",
      replication_schedule: null,
      replication_filter: filter,
      sync_enabled: false,
    });
    expect(queue).toBeDisabled();
    await user.selectOptions(screen.getByRole("combobox", { name: "Destination" }), home.id);
    expect(repository).toHaveValue("");
    expect(screen.queryByRole("combobox", { name: "Replication mode" })).toBeNull();
    await user.selectOptions(repository, repo.id);
    expect(await screen.findByRole("combobox", { name: "Replication mode" })).toHaveValue("none");
    expect(screen.getByRole("button", { name: "Queue missing files" })).toBeDisabled();
  });

  it("does not allow a subscription overwrite after a failed read", async () => {
    const user = userEvent.setup();
    server.use(
      http.get("*/api/v1/repositories", () => HttpResponse.json({ items: [repo], pagination: { total: 1 } })),
      http.get(peers + "/" + archive.id + "/repositories", () => new HttpResponse(null, { status: 503 })),
    );
    renderApp(page);
    await user.click(await screen.findByText("Servers and replication subscriptions"));
    await screen.findByRole("option", { name: repo.key });
    await user.selectOptions(screen.getByRole("combobox", { name: "Repository" }), repo.id);
    expect(await screen.findByText("Failed to load subscriptions")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save subscription" })).toBeNull();
  });
});

describe("transfer details and recovery", () => {
  it("identifies the current source checksum and only offers retry for a failed push", async () => {
    const user = userEvent.setup();
    const hash = "ab0123ef".repeat(8);
    const [push, deletion] = transfersState.tasks.failed;
    push.source_sha256 = hash;
    deletion.task_type = "delete";
    const attempts: string[] = [];
    server.use(
      http.post(peers + "/transfers/tasks/:id/retry", ({ params }) => {
        attempts.push(String(params.id));
        if (attempts.length === 1) return HttpResponse.json({ message: "Source unavailable" }, { status: 409 });
        transfersState.tasks.failed = [deletion];
        return new HttpResponse(null, { status: 204 });
      }),
    );
    renderApp(page);
    await screen.findByText("reranker/model.safetensors");
    expect(screen.queryByRole("button", { name: "Retry push" })).toBeNull();
    await user.click(screen.getByRole("tab", { name: /Failed/ }));
    const digest = await screen.findByTitle("Current source · sha256:" + hash);
    expect(digest).toHaveTextContent("sha256:" + hash.slice(0, 12));
    await user.click(screen.getByRole("button", { name: "Retry push" }));
    expect(await screen.findByText("Source unavailable")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry push" }));
    await waitFor(() => expect(digest).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Retry push" })).toBeNull();
    expect(attempts).toEqual([push.id, push.id]);
  });
});
