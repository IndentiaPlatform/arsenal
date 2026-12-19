import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

it("picks scan targets by searching instead of pasting UUIDs", async () => {
  const requests: unknown[] = [];
  server.use(
    http.post("*/api/v1/security/scan", async ({ request }) => {
      requests.push(await request.json());
      return HttpResponse.json({ message: "Demo scan", artifacts_queued: 1 });
    }),
  );
  const user = userEvent.setup();
  renderApp("/admin/scanning");
  await user.click(await screen.findByRole("button", { name: /Start scan/i }));
  const search = await screen.findByRole("textbox", { name: /Search artifact/i });
  expect(screen.queryByText(/^UUID$/)).not.toBeInTheDocument();
  await user.type(search, "example");
  const artifact = await screen.findByRole("option", { name: /example-1\.0\.jar/ });
  expect(artifact).toBeInTheDocument();
  const picker = screen.getByRole("combobox", { name: "Artifact" });
  await user.selectOptions(picker, artifact);
  expect(picker).toHaveValue("10000000-0000-4000-8000-000000000001");
  const confirm = screen.getByRole("button", { name: /Confirm/i });
  expect(confirm).toBeEnabled();
  await user.click(confirm);
  await waitFor(() =>
    expect(requests).toEqual([{ artifact_id: "10000000-0000-4000-8000-000000000001" }]),
  );
});

it("selects a staging repository from the repository list instead of a UUID field", async () => {
  const user = userEvent.setup();
  renderApp("/admin/scanning/curation");
  const select = await screen.findByRole("combobox", { name: /Staging repository/i });
  expect(select).toBeInTheDocument();
  expect(screen.queryByPlaceholderText(/UUID/i)).not.toBeInTheDocument();
  await screen.findByRole("option", { name: /staging-local/ });
  await user.selectOptions(select, "40000000-0000-4000-8000-000000000004");
  expect(await screen.findByText(/example/)).toBeInTheDocument();
});
