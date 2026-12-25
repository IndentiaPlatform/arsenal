import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { mockUser } from "../mocks/data";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

it("opens native jobs and picks files from search instead of typing IDs or digests", async () => {
  server.use(
    http.get("*/api/v1/auth/me", () => HttpResponse.json({ ...mockUser, runtime: "indentiadb" })),
    http.get("*/api/v1/jobs", () =>
      HttpResponse.json({
        items: [{ id: "job-1234-uuid", kind: "integrity", state: "completed", createdAt: 1, attempts: 1 }],
        more: false,
      }),
    ),
    http.get("*/api/v1/jobs/job-1234-uuid", () =>
      HttpResponse.json({
        state: "completed",
        createdAt: 1,
        attempts: 1,
        task: { kind: "integrity", repository: "libs-release-local", path: "com/example/example-1.0.jar" },
        result: { verified: true },
      }),
    ),
  );
  const user = userEvent.setup();
  renderApp("/admin/jobs");
  expect(await screen.findByRole("heading", { name: "Jobs" })).toBeInTheDocument();
  expect(screen.queryByPlaceholderText("UUID")).not.toBeInTheDocument();
  await user.type(screen.getByLabelText(/Find file/), "example");
  const fileOption = await screen.findByRole("option", { name: /libs-release-local · com\/example\/example-1\.0\.jar/ });
  await user.selectOptions(screen.getByRole("combobox", { name: /Matching file/ }), fileOption);
  expect(screen.getByRole("button", { name: "Verify integrity" })).toBeEnabled();
  const openJob = screen.getByRole("combobox", { name: /Open job/ });
  await screen.findByRole("option", { name: /job-1234|integrity/i });
  await user.selectOptions(openJob, "job-1234-uuid");
  await waitFor(() => expect(screen.getByText("Integrity verified")).toBeInTheDocument());
});
