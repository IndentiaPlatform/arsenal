import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

it("syncs by credential alias and requires confirmation for a digest-bound release", async () => {
  const source = { name: "MATRIX", endpoint: "https://models.example.org", authenticated: true };
  const body = { source: "MATRIX", repository: "models", model: "qa/tiny", revision: "main" };
  const state = { id: "1", request: body, completed: 0, total: 1, bytes: 0, state: "running" };
  const summary = {
    id: "snapshot",
    model: body.model,
    commit: "b".repeat(40),
    sha256: "c".repeat(64),
    state: "review",
    repository: "models",
    files: 1,
    bytes: 20,
    created: new Date().toISOString(),
  };
  const requests: unknown[] = [];
  server.use(
    http.get("*/api/v1/models/sources", () => HttpResponse.json([source])),
    http.get("*/api/v1/models/catalog/models", () => HttpResponse.json([summary])),
    http.post("*/api/v1/models/sync", async ({ request }) => {
      requests.push(await request.json());
      return HttpResponse.json(state, { status: 202 });
    }),
    http.get("*/api/v1/models/sync/1", () => HttpResponse.json({ ...state, state: "completed", snapshot: summary.id, completed: 1 })),
    http.get("*/api/v1/models/snapshots/snapshot", () =>
      HttpResponse.json({
        ...summary,
        metadata: { weights: 1, tensorElements: 12, scan: "data-only-v1" },
        manifest: { ...summary, endpoint: source.endpoint, files: [] },
        decisions: [],
        evidence: [],
      }),
    ),
    http.post("*/api/v1/models/snapshots/snapshot/decision", async ({ request }) => {
      requests.push(await request.json());
      summary.state = "released";
      return HttpResponse.json(summary);
    }),
  );
  renderApp("/admin/models");
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Model"), body.model);
  await user.click(screen.getByRole("button", { name: "Start sync" }));
  await user.click(await screen.findByRole("button", { name: "Review snapshot" }));
  await user.click(await screen.findByRole("button", { name: "Release snapshot" }));
  expect(requests).toEqual([body]);
  await user.click(screen.getByRole("button", { name: "Confirm release" }));
  await waitFor(() => expect(requests).toEqual([body, { sha256: summary.sha256, expected_decisions: 0, state: "released" }]));
  expect(await screen.findByText(/HF_ENDPOINT=/)).toBeInTheDocument();
});
