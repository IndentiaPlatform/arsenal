import { fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import type { DockerRoute } from "../api/transfers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

const page = "/admin/repositories/local/docker-local/edit?tab=advanced";
const url = "*/artifactory/api/repositories/docker-local";
const preview = "docker pull " + window.location.host + "/docker-local/<image>:<tag>";

function mockRouting(initial: DockerRoute, connector = true) {
  let route = initial;
  const saved: DockerRoute[] = [];
  server.use(
    http.get(url, () =>
      HttpResponse.json({
        key: "docker-local",
        packageType: "docker",
        rclass: "local",
        dockerRouting: route,
        dockerPathEnabled: !connector || route.usePath,
        dockerConnector: connector ? { port: 5000, host: route.connectorHost, pathEnabled: route.usePath } : undefined,
      }),
    ),
    http.get(url + "/registry-policy", () =>
      HttpResponse.json({ immutableTags: [], requireSignature: false, trustedPublicKeys: [] }),
    ),
    http.put(url + "/docker-routing", async ({ request }) => {
      route = (await request.json()) as DockerRoute;
      saved.push(route);
      return HttpResponse.json(route);
    }),
  );
  return saved;
}

describe("Docker routing", () => {
  it("adds a main-host path to a port, trims host and fallback values, then clears the overrides", async () => {
    const user = userEvent.setup();
    const saved = mockRouting({ usePath: false, connectorHost: null, fallback: null });
    renderApp(page);
    const toggle = await screen.findByRole("switch", { name: "Also serve the repository path on the main host" });
    const save = screen.getByRole("button", { name: "Save routing" });
    const host = screen.getByLabelText("Host for HTTP port 5000");
    const fallback = screen.getByLabelText("When an image is missing, fetch via");
    expect(save).toBeDisabled();
    expect(screen.queryByText(preview)).toBeNull();
    await user.click(toggle);
    expect(screen.getByText(preview)).toBeInTheDocument();
    fireEvent.change(host, { target: { value: "  registry.example.test " } });
    fireEvent.change(fallback, { target: { value: " proxy/docker-local  " } });
    await user.click(save);
    await waitFor(() => expect(screen.getByText("Saved")).toBeInTheDocument());
    expect(save).toBeDisabled();
    expect(saved).toEqual([{ usePath: true, connectorHost: "registry.example.test", fallback: "proxy/docker-local" }]);
    await user.click(toggle);
    expect(screen.queryByText(preview)).toBeNull();
    fireEvent.change(host, { target: { value: " " } });
    fireEvent.change(fallback, { target: { value: "" } });
    await user.click(save);
    await screen.findByText("Saved");
    expect(saved[1]).toEqual({ usePath: false, connectorHost: null, fallback: null });
  });

  it("keeps the existing path on a native repository and shows a failed fallback save in Dutch", async () => {
    const user = userEvent.setup();
    const saved = mockRouting({ usePath: false, connectorHost: null, fallback: null }, false);
    server.use(
      http.put(url + "/docker-routing", () => HttpResponse.json({ message: "Onbekende proxy" }, { status: 400 }), { once: true }),
    );
    renderApp(page, "nl");
    const fallback = await screen.findByLabelText("Bij ontbrekend image ophalen via");
    expect(screen.getByText(preview)).toBeInTheDocument();
    expect(screen.queryByLabelText(/Host voor HTTP-poort/)).toBeNull();
    expect(screen.queryByRole("switch", { name: /repositorypad/ })).toBeNull();
    fireEvent.change(fallback, { target: { value: "proxy/docker-local" } });
    const save = screen.getByRole("button", { name: "Routering opslaan" });
    await user.click(save);
    expect(await screen.findByText("Onbekende proxy")).toBeInTheDocument();
    expect(saved).toHaveLength(0);
    expect(fallback).toHaveValue("proxy/docker-local");
    await user.click(save);
    await screen.findByText("Opgeslagen");
    expect(saved).toEqual([{ usePath: false, connectorHost: null, fallback: "proxy/docker-local" }]);
  });
});
