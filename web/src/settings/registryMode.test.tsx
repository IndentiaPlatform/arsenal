import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { http, HttpResponse } from "msw";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { maintenanceState } from "../mocks/maintenance";

describe("registry write access", () => {
  it("dismisses a stale confirmation when another node changes the mode", async () => {
    const user = userEvent.setup();
    let frozen = false;
    server.use(http.get("*/api/v1/admin/registry-mode", () =>
      HttpResponse.json({ read_only: frozen, multi_node: true }),
    ));
    const { client } = renderApp("/admin/settings", "en");
    await user.click(await screen.findByRole("button", { name: /Enable read-only mode/ }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    frozen = true;
    await act(async () => {
      await client.refetchQueries({ queryKey: ["registry-mode"] });
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: /Resume writes/ })).toBeEnabled();
      expect(screen.getByText(/Multi-node coordination enabled/)).toBeInTheDocument();
    });
    // The local tab must not send a PUT while reacting to the other node.
    expect(maintenanceState.readOnly).toBe(false);
  });

  it.each([
    ["nl", "Alleen-lezen inschakelen", "Bevestigen", "Schrijven hervatten", "Lezen en schrijven"],
    ["en", "Enable read-only mode", "Confirm", "Resume writes", "Read and write"],
  ] as const)("requires confirmation before freezing or resuming in %s", async (locale, freeze, confirm, resume, enabled) => {
    const user = userEvent.setup();
    renderApp("/admin/settings", locale);
    const change = async (label: string, before: boolean) => {
      await user.click(await screen.findByRole("button", { name: new RegExp(label) }));
      expect(maintenanceState.readOnly).toBe(before);
      const dialog = within(await screen.findByRole("dialog"));
      await user.click(dialog.getByRole("button", { name: confirm }));
    };
    await change(freeze, false);
    await change(resume, true);
    expect(await screen.findByText(enabled)).toBeInTheDocument();
    expect(maintenanceState.readOnly).toBe(false);
  });
});
