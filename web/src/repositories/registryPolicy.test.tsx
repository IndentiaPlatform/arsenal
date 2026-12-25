import { fireEvent, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

const page = "/admin/repositories/local/docker-local/edit?tab=advanced";
const route = "*/artifactory/api/repositories/docker-local/registry-policy";
const empty = { immutableTags: [], requireSignature: false, trustedPublicKeys: [] };

describe("container policy", () => {
  it("loads and saves repository tag rules separately from editor changes", async () => {
    const user = userEvent.setup();
    let saved: unknown;
    server.use(
      http.get(route, () => HttpResponse.json(empty)),
      http.put(route, async ({ request }) => {
        saved = await request.json();
        return HttpResponse.json({ ...empty, immutableTags: ["release-*", "v?.0"] });
      }),
    );
    renderApp(page);
    const input = await screen.findByLabelText("Immutable tags");
    fireEvent.change(input, { target: { value: "invalid/tag" } });
    const button = screen.getByRole("button", { name: "Save container policy" });
    expect(button).toBeDisabled();
    fireEvent.change(input, { target: { value: "release-*\nv?.0" } });
    await user.click(button);
    expect(await screen.findByText("Container policy saved.")).toBeInTheDocument();
    expect(saved).toEqual({ ...empty, immutableTags: ["release-*", "v?.0"] });
    expect(button).toBeDisabled();
  });

  it("requires a public key before enabling signature enforcement in Dutch", async () => {
    const user = userEvent.setup();
    server.use(http.get(route, () => HttpResponse.json(empty)));
    renderApp(page, "nl");
    await user.click(await screen.findByRole("switch", { name: "Ondertekende images verplichten" }));
    expect(screen.getByText("Geef één tot acht openbare PEM-sleutels op.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Containerbeleid opslaan" })).toBeDisabled();
  });

  it("keeps settings unavailable when the existing policy cannot be read", async () => {
    server.use(http.get(route, () => HttpResponse.json({ message: "Failed" }, { status: 503 })));
    renderApp(page);
    expect(await screen.findByText(/Could not load policy/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save container policy" })).toBeNull();
  });
});
