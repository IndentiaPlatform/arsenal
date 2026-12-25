import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it } from "vitest";
import { mockUser } from "../mocks/data";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

const robot = {
  id: 327, name: "svc-harbor-build", disable: false,
  permissions: [{ kind: "project", namespace: "docker-hosted", access: [
    { resource: "repository", action: "pull" }, { resource: "repository", action: "push" },
  ] }],
};

it("creates a scoped robot, shows the token once, and confirms revocation", async () => {
  const user = userEvent.setup();
  const issued = "one-time-test-value";
  let sent: unknown;
  let present = false;
  let deleted = "";
  server.use(
    http.get("*/api/v2.0/projects", () => HttpResponse.json([{ name: "docker-hosted" }])),
    http.get("*/api/v2.0/robots", () => HttpResponse.json(present ? [robot] : [])),
    http.post("*/api/v2.0/robots", async ({ request }) => {
      sent = await request.json();
      present = true;
      return HttpResponse.json({ id: robot.id, name: robot.name, secret: issued, expires_at: 1893456000 }, { status: 201 });
    }),
    http.delete("*/api/v2.0/robots/:id", ({ params }) => {
      deleted = String(params.id);
      present = false;
      return new HttpResponse(null, { status: 200 });
    }),
  );
  const { client } = renderApp("/admin/tokens");
  await user.click(await screen.findByRole("button", { name: "Project robots" }));
  await user.click(await screen.findByRole("button", { name: "New robot" }));
  const submit = screen.getByRole("button", { name: "Create robot" });
  expect(submit).toBeDisabled();
  const name = await screen.findByRole("textbox", { name: "Robot name" });
  await user.type(name, "build");
  await user.selectOptions(screen.getByRole("combobox", { name: "Harbor project" }), "docker-hosted");
  const permissions = screen.getByRole("combobox", { name: "Permissions" });
  expect(permissions).toHaveValue("pull");
  await user.selectOptions(permissions, "push");
  expect(screen.getByRole("spinbutton")).toHaveValue(30);
  await user.click(submit);
  expect(await screen.findByDisplayValue(issued)).toHaveAttribute("readonly");
  expect(screen.getByDisplayValue(robot.name)).toBeInTheDocument();
  expect(sent).toEqual({ level: "project", name: "build", duration: 30, permissions: robot.permissions });
  expect(JSON.stringify(client.getQueriesData({}))).not.toContain(issued);
  expect(JSON.stringify(client.getMutationCache().getAll().map((entry) => entry.state))).not.toContain(issued);
  for (const storage of [localStorage, sessionStorage]) {
    for (let i = 0; i < storage.length; i++) expect(storage.getItem(storage.key(i)!)).not.toContain(issued);
  }
  await user.click(screen.getByRole("button", { name: "Done" }));
  expect(screen.queryByDisplayValue(issued)).not.toBeInTheDocument();
  expect(await screen.findByText("docker-hosted · Pull and push")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Revoke " + robot.name }));
  const confirm = await screen.findByRole("dialog", { name: "Revoke " + robot.name + "?" });
  expect(deleted).toBe("");
  await user.click(within(confirm).getByRole("button", { name: "Revoke" }));
  expect(await screen.findByText("Revoked " + robot.name + ".")).toBeInTheDocument();
  expect(await screen.findByText("No project robots yet.")).toBeInTheDocument();
  expect(deleted).toBe(String(robot.id));
});

it("supports Dutch pagination and leaves a refused revocation open", async () => {
  const user = userEvent.setup();
  server.use(
    http.get("*/api/v2.0/robots", ({ request }) => {
      const second = new URL(request.url).searchParams.get("page") === "2";
      return HttpResponse.json(second ? [{ ...robot, disable: true }] : [], { headers: { "X-Total-Count": "21" } });
    }),
    http.delete("*/api/v2.0/robots/:id", () => HttpResponse.json({ errors: [{ message: "Geen toegang" }] }, { status: 403 })),
  );
  renderApp("/admin/tokens", "nl");
  await user.click(await screen.findByRole("button", { name: "Projectrobots" }));
  await user.click(await screen.findByRole("button", { name: "Volgende pagina" }));
  expect(await screen.findByText("Uitgeschakeld")).toBeInTheDocument();
  expect(screen.getByText("docker-hosted · Pullen en pushen")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: robot.name + " intrekken" }));
  await user.click(await screen.findByRole("button", { name: "Intrekken" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Geen toegang");
  await user.click(screen.getByRole("button", { name: "Annuleren" }));
  expect(await screen.findByText(robot.name)).toBeInTheDocument();
});

it("does not offer project robots on the personal token page", async () => {
  state.isAdmin = false;
  renderApp("/tokens");
  expect(await screen.findByText("Your access tokens. Revoke one you no longer use.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Project robots" })).not.toBeInTheDocument();
});

it("keeps the native workspace free of Harbor calls", async () => {
  let calls = 0;
  server.use(
    http.get("*/api/v1/auth/me", () => HttpResponse.json({ ...mockUser, runtime: "indentiadb" })),
    http.get("*/api/v2.0/robots", () => { calls++; return HttpResponse.json([]); }),
  );
  renderApp("/admin/tokens");
  await waitFor(() => expect(screen.getByRole("main")).toBeInTheDocument());
  expect(screen.queryByRole("button", { name: "Project robots" })).not.toBeInTheDocument();
  expect(calls).toBe(0);
});
