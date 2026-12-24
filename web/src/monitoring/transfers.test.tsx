import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import type { LiveTransfer } from "../api";
import { server } from "../mocks/server";
import { seedTransfers, transfersState } from "../mocks/transfers";
import { renderApp } from "../test/render";
import {
  formatBandwidth,
  formatDuration,
  hostOf,
  isPaused,
  itemName,
  percentDone,
  secondsLeft,
  speedRows,
  totalCounts,
  transferNodes,
} from "./transfersModel";

const PAGE = "/admin/monitoring/transfers";
const base = seedTransfers();

describe("transfers model", () => {
  it("puts transfers with their peer and adds senders that are not registered", () => {
    const stranger: LiveTransfer = { ...base.receiving[0], id: "r2", peer_name: null };
    const nodes = transferNodes({ ...base, receiving: [...base.receiving, stranger] }, transfersState.counts);
    expect(nodes.map((n) => [n.name, n.sending.length, n.receiving.length])).toEqual([
      ["archive", 0, 0],
      ["homelab", 3, 1],
      [undefined, 0, 1],
    ]);
    expect(nodes[1].counts?.waiting).toBe(3);
    expect(nodes[2].peer).toBeUndefined();
  });

  it("gives progress and time left only where they mean something", () => {
    const x: LiveTransfer = { ...base.sending[0], size_bytes: 1000, done_bytes: 999, bytes_per_second: 10 };
    expect(percentDone(x)).toBe(99);
    expect(percentDone({ size_bytes: 1000, done_bytes: 1000 })).toBe(100);
    expect(percentDone({ size_bytes: 0, done_bytes: 0 })).toBe(100);
    expect(percentDone({ size_bytes: null, done_bytes: 5 })).toBeUndefined();
    expect(secondsLeft({ ...x, done_bytes: 900 })).toBe(10);
    expect(secondsLeft({ ...x, bytes_per_second: 0 })).toBeUndefined();
    expect(secondsLeft({ ...x, state: "interrupted" })).toBeUndefined();
  });

  it("formats durations, limits, names and hosts", () => {
    expect([0.2, 59.1, 90, 3600, 3900].map(formatDuration)).toEqual(["1 s", "1 min", "2 min", "1 h", "1 h 5 min"]);
    expect([null, 0, 64_000, 2_500_000, 1e9].map(formatBandwidth)).toEqual([undefined, undefined, "64 kbit/s", "2.5 Mbit/s", "1 Gbit/s"]);
    expect(itemName("v2/team/app/manifests/1.0")).toBe("team/app:1.0");
    expect(itemName("v2/app/manifests/sha256:ab")).toBe("app@sha256:ab");
    expect(itemName("a/b.jar")).toBe("a/b.jar");
    expect(itemName(null)).toBe("—");
    expect(hostOf("https://x.example.test:8443/path")).toBe("x.example.test:8443");
    expect(hostOf("nonsense")).toBe("nonsense");
  });

  it("turns steps into speeds, adds up counts and knows a pause has passed", () => {
    expect(speedRows([{ at: 0, sent_bytes: 500, received_bytes: 20 }], 10)[0]).toMatchObject({ sent: 50, received: 2 });
    expect(totalCounts(transfersState.counts)).toMatchObject({ waiting: 3, failed: 2, completed: 142 });
    const [archive, homelab] = base.peers;
    expect(isPaused(archive, base.generated_at)).toBe(true);
    expect(isPaused(archive, "2027-01-01T00:00:00Z")).toBe(false);
    expect(isPaused(homelab, base.generated_at)).toBe(false);
  });
});

describe("transfers page", () => {
  it("shows the speeds, the instances and every running transfer", async () => {
    renderApp(PAGE);
    expect(await screen.findByRole("heading", { name: "Transfers between instances", level: 1 })).toBeInTheDocument();
    const kpis = await screen.findByRole("group", { name: "Overview" });
    expect(within(kpis).getByText("21.0 MB/s")).toBeInTheDocument();
    expect(within(kpis).getByText("3 transfers")).toBeInTheDocument();
    expect(within(kpis).getByText("1 transfer")).toBeInTheDocument();
    expect(await within(kpis).findByText("142")).toBeInTheDocument();

    const [archive, homelab] = within(screen.getByRole("list", { name: "Other instances" })).getAllByRole("listitem");
    expect(within(archive).getByText("Offline")).toBeInTheDocument();
    expect(within(archive).getByText(/Paused after failures/)).toBeInTheDocument();
    expect(within(archive).getAllByText("idle")).toHaveLength(2);
    expect(within(homelab).getByText("Online")).toBeInTheDocument();
    expect(within(homelab).getByText("5.0 MB/s")).toBeInTheDocument();
    expect(within(homelab).getByText("at most 200 Mbit/s")).toBeInTheDocument();
    expect(within(homelab).getByText("3 waiting")).toBeInTheDocument();

    const running = within(screen.getByRole("list", { name: "In progress" })).getAllByRole("listitem");
    expect(running).toHaveLength(4);
    expect(within(running[0]).getByRole("progressbar", { name: "Layer 3 of 7" })).toBeInTheDocument();
    expect(within(running[0]).getByText("268.0 MB of 412.0 MB")).toBeInTheDocument();
    expect(within(running[0]).getByText("12 s left")).toBeInTheDocument();
    expect(within(running[0]).getByText("went on from 96.0 MB")).toBeInTheDocument();
    expect(within(running[2]).getByText("Receiver is checking and storing")).toBeInTheDocument();
    expect(within(running[3]).getByText("from homelab")).toBeInTheDocument();
  });

  it("lists what waits, what failed and why, and what arrived", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    expect(await screen.findByText("indentia/searchapp:4f1c2e9", { selector: "td *" })).toBeInTheDocument();
    expect(screen.getByText("Delete", { selector: "td *" })).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: /Failed/ }));
    expect(await screen.findByText("HTTP request failed: connection refused")).toBeInTheDocument();
    expect(screen.getByText("3 of 3, gave up")).toBeInTheDocument();
    expect(screen.getByText("1 of 3, will be tried again")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: /Arrived/ }));
    expect(await screen.findByText("tools/ig-2.3.1.tar.gz")).toBeInTheDocument();
    expect(screen.getByText("8 s")).toBeInTheDocument();
  });

  it("says so when there is no peer and nothing moves", async () => {
    transfersState.live = { ...base, peers: [], sending: [], receiving: [], history: [] };
    transfersState.counts = [];
    transfersState.tasks.waiting = [];
    renderApp(PAGE);
    expect(await screen.findByText("No other instances")).toBeInTheDocument();
    expect(screen.getByText("Nothing is being transferred right now.")).toBeInTheDocument();
    expect(screen.getByText("Nothing was transferred in the last 15 minutes.")).toBeInTheDocument();
    expect(await screen.findByText("Nothing is waiting.")).toBeInTheDocument();
  });

  it("marks an interrupted transfer from an unknown sender", async () => {
    transfersState.live = {
      ...base,
      sending: [],
      receiving: [{ ...base.receiving[0], peer_name: null, repository: "", size_bytes: null, state: "interrupted" }],
    };
    renderApp(PAGE);
    expect(await screen.findByText("Interrupted, trying again")).toBeInTheDocument();
    expect(screen.getByText("from Unknown sender")).toBeInTheDocument();
    expect(screen.getByText("Sends to this instance")).toBeInTheDocument();
  });

  it("keeps the last figures when the server stops answering", async () => {
    const { client } = renderApp(PAGE);
    await screen.findByRole("group", { name: "Overview" });
    const down = () => HttpResponse.json({ errors: [{ status: 500, message: "Server exploded" }] }, { status: 500 });
    server.use(http.get("*/api/v1/peers/transfers", down));
    await client.refetchQueries({ queryKey: ["transfers", "live"] });
    expect(await screen.findByText(/The server does not answer/)).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "In progress" })).toBeInTheDocument();
  });

  it("shows an error when nothing was read yet, and is in the Dutch navigation", async () => {
    server.use(http.get("*/api/v1/peers/transfers", () => HttpResponse.json({ errors: [{ status: 500, message: "Server exploded" }] }, { status: 500 })));
    renderApp(PAGE, "nl");
    expect(await screen.findByText(/Server exploded/)).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "Overdrachten" }).some((a) => a.getAttribute("href") === PAGE)).toBe(true);
  });
});
