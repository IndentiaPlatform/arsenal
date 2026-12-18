import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

async function openForm() {
  server.use(
    http.get("*/api/v1/distribution/edges", () => HttpResponse.json([])),
    http.get("*/api/v1/distribution/jobs", () => HttpResponse.json([])),
  );
  const user = userEvent.setup();
  renderApp("/distribution");
  await user.click(await screen.findByRole("tab", { name: "Dragonfly preheat" }));
  const start = screen.getByRole("button", { name: "Start preheat" });
  expect(start).toBeDisabled();
  await user.type(screen.getByLabelText("Image path"), "local/team/app");
  await user.type(screen.getByLabelText("Tag or digest"), "v1");
  await user.click(start);
  return user;
}

it("starts exactly one preheat and refreshes the same job", async () => {
  const requests: unknown[] = [];
  server.use(
    http.post("*/api/v1/dragonfly/preheat", async ({ request }) => {
      requests.push(await request.json());
      return HttpResponse.json({ id: 7, type: "preheat", state: "PENDING" }, { status: 202 });
    }),
    http.get("*/api/v1/dragonfly/preheat/7", () => HttpResponse.json({ id: 7, type: "preheat", state: "SUCCESS" })),
  );
  const user = await openForm();
  expect(await screen.findByText(/Job #7.*PENDING/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Refresh status" }));
  expect(await screen.findByText(/Job #7.*SUCCESS/)).toBeInTheDocument();
  expect(requests).toEqual([{ image: "local/team/app", reference: "v1" }]);
});

it("shows an unavailable manager without suggesting a job was created", async () => {
  server.use(http.post("*/api/v1/dragonfly/preheat", () => HttpResponse.json({ message: "Unavailable" }, { status: 503 })));
  await openForm();
  expect(await screen.findByText("Dragonfly request failed")).toBeInTheDocument();
  expect(screen.queryByText("Refresh status")).not.toBeInTheDocument();
});
