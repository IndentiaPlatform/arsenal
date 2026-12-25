import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { parseClusters } from "./RegistryPanel";

const endpoint = "*/api/v1/registry-distribution/jobs";
const target = { id: "production", registry: "https://harbor.example.org", repository: "docker-hosted", namespace: "team", on_push: true };
const job = {
  id: "id-1",
  operation: "registry_push",
  initiated_by: "admin",
  created_at: "2026-01-02T03:04:05Z",
  status: "failed",
  target_summary: {
    target: target.id,
    destination: "https://harbor.example.org/team/app",
    tag: "release",
    image: { image: "docker-hosted/app", reference: "v1" },
    digest: "sha256:" + "a".repeat(64),
    attempts: 3,
    manager_id: null,
    message: "Blob upload interrupted",
  },
};

it("accepts only distinct, bounded scheduler IDs", () => {
  expect(parseClusters("")).toEqual([]);
  expect(parseClusters("1, 3")).toEqual([1, 3]);
  for (const raw of ["0", "999999999999999999999", "1.5", "1, 1", "1,", "-1", Array.from({ length: 65 }, (_, i) => i + 1).join(",")])
    expect(parseClusters(raw)).toBeNull();
});

it("uses the chosen peer scope and cluster subset", async () => {
  const submitted: unknown[] = [];
  server.use(
    http.post("*/api/v1/dragonfly/preheat", async ({ request }) => {
      submitted.push(await request.json());
      return HttpResponse.json({ id: 9, type: "preheat", state: "PENDING" });
    }),
  );
  const user = userEvent.setup();
  renderApp("/distribution", "nl");
  await user.click(await screen.findByRole("tab", { name: "Dragonfly voorverwarmen" }));
  await user.type(screen.getByLabelText("Imagepad"), "local/team/app");
  await user.type(screen.getByLabelText("Tag of digest"), "v2");
  await user.selectOptions(screen.getByLabelText("Bereik"), "all_peers");
  const input = screen.getByLabelText("Schedulercluster-ID’s");
  const button = screen.getByRole("button", { name: "Voorverwarmen starten" });
  await user.type(input, "1, 1");
  expect(button).toBeDisabled();
  await user.clear(input);
  await user.type(input, "1, 3");
  await user.click(button);
  expect(await screen.findByText(/Taak #9/)).toBeInTheDocument();
  expect(submitted).toEqual([{ image: "local/team/app", reference: "v2", scope: "all_peers", scheduler_cluster_ids: [1, 3] }]);
});

it("keeps an unconfirmed Dragonfly submission visible without a retry button", async () => {
  const unconfirmed = {
    ...job,
    operation: "registry_preheat",
    target_summary: {
      ...job.target_summary,
      destination: "",
      manager_id: null,
      message: "Submission unconfirmed. Check Dragonfly before resubmitting.",
    },
  };
  server.use(http.get(endpoint, () => HttpResponse.json({ targets: [], jobs: [unconfirmed] })));
  const user = userEvent.setup();
  renderApp("/distribution");
  await user.click(await screen.findByRole("tab", { name: "Dragonfly preheat" }));
  expect(await screen.findByText(/Submission unconfirmed/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
});

it("submits only an operator alias for a matching hosted repository", async () => {
  const requests: unknown[] = [];
  server.use(
    http.get(endpoint, () => HttpResponse.json({ targets: [target], jobs: [] })),
    http.post(endpoint, async ({ request }) => {
      requests.push(await request.json());
      return HttpResponse.json({ ...job, status: "pending" });
    }),
  );
  const user = userEvent.setup();
  renderApp("/distribution");
  await user.click(await screen.findByRole("tab", { name: "External registries" }));
  await user.selectOptions(screen.getByLabelText("Destination registry"), await screen.findByRole("option", { name: /production/ }));
  const image = screen.getByLabelText("Image path");
  await user.type(image, "other/app");
  await user.type(screen.getByLabelText("Tag or digest"), "v1");
  await user.type(screen.getByLabelText("Destination tag"), "release");
  const button = screen.getByRole("button", { name: "Start copy" });
  expect(button).toBeDisabled();
  await user.clear(image);
  await user.type(image, "docker-hosted/app");
  expect(screen.getByText("https://harbor.example.org/team/app:release")).toBeInTheDocument();
  await user.click(button);
  await waitFor(() => expect(requests).toEqual([{ image: "docker-hosted/app", reference: "v1", target: "production", tag: "release" }]));
  expect(await screen.findByText(/Queued · sha256/)).toBeInTheDocument();
});

it("retries the existing job by ID and reloads its status", async () => {
  let retries = 0;
  server.use(
    http.get(endpoint, () => HttpResponse.json({ targets: [target], jobs: [{ ...job, status: retries ? "pending" : "failed" }] })),
    http.post(endpoint + "/id-1/retry", () => {
      retries++;
      return HttpResponse.json({ ...job, status: "pending" });
    }),
  );
  const user = userEvent.setup();
  renderApp("/distribution");
  await user.click(await screen.findByRole("tab", { name: "External registries" }));
  await user.click(await screen.findByRole("button", { name: "Retry" }));
  expect(await screen.findByText("Queued")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  expect(retries).toBe(1);
});
