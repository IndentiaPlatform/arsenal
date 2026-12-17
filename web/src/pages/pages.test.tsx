import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { renderApp } from "../test/render";

describe("pages", () => {
  it("renders the shell with product name and overview", async () => {
    renderApp("/");
    expect(await screen.findByRole("heading", { name: "Overview" })).toBeInTheDocument();
    expect(screen.getAllByText("Indentia Arsenal").length).toBeGreaterThan(0);
    expect(await screen.findByText("Online")).toBeInTheDocument();
    expect(await screen.findByText("0.0.0-mock")).toBeInTheDocument();
  });

  it("renders Dutch strings", async () => {
    renderApp("/admin/tokens", "nl");
    expect(await screen.findByRole("heading", { name: "Toegangstokens" })).toBeInTheDocument();
  });
});
