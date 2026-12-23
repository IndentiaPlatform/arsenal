import { screen } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { mockUser } from "../mocks/data";
import { renderApp } from "../test/render";

it("lists hub models and opens the model detail with README and quants", async () => {
  const { router } = renderApp("/models");
  expect(await screen.findByText("acme/tiny-llama")).toBeInTheDocument();
  await router.navigate("/models/acme/tiny-llama");
  expect(await screen.findByText("Tiny Llama (Dutch)")).toBeInTheDocument();
  expect(await screen.findByText("Architectuur")).toBeInTheDocument();
  const user = userEvent.setup();
  await user.click(screen.getByRole("tab", { name: /Files/ }));
  expect(await screen.findByText("model.safetensors")).toBeInTheDocument();
});

it("renders the dataset viewer with rows from the datasets-server API", async () => {
  renderApp("/datasets/acme/dutch-reviews");
  expect(await screen.findByText("Dataset Viewer")).toBeInTheDocument();
  expect(await screen.findByText("Geweldig product nummer 1")).toBeInTheDocument();
  expect(await screen.findByText("Column statistics")).toBeInTheDocument();
});

it("shows discover upstream results with an in-Arsenal marker", async () => {
  renderApp("/discover");
  expect(await screen.findByText("meta-llama/Llama-3.2-3B-Instruct-GGUF")).toBeInTheDocument();
  expect(screen.getByText("In Arsenal")).toBeInTheDocument();
});

it("previews and starts S3 and Hugging Face imports", async () => {
  const user = userEvent.setup();
  renderApp("/import");
  const s3Input = await screen.findByLabelText("S3 URL");
  await user.type(
    s3Input,
    "s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/",
  );
  await user.click(screen.getByRole("button", { name: /Inspect bucket/ }));
  expect(await screen.findByText("Bucket reachable")).toBeInTheDocument();
  expect(await screen.findByDisplayValue("OpenUncensored")).toBeInTheDocument();
  expect(screen.getByDisplayValue("DeepSeek-V4.1-Flash-1214-Uncensored")).toBeInTheDocument();

  await user.click(screen.getByRole("tab", { name: /Hugging Face/ }));
  await user.type(
    await screen.findByLabelText("Hugging Face URL"),
    "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214",
  );
  await user.click(screen.getByRole("button", { name: /Inspect URL/ }));
  expect(await screen.findByText("deepseek-ai/DeepSeek-V4.1-Flash-1214")).toBeInTheDocument();
  const start = await screen.findByRole("button", { name: /Download into Arsenal/ });
  expect(start).toBeEnabled();
});

it("uses the hub pages inside the native runtime shell", async () => {
  server.use(http.get("*/api/v1/auth/me", () => HttpResponse.json({ ...mockUser, runtime: "indentiadb" })));
  renderApp("/models");
  expect(await screen.findByText("acme/tiny-llama")).toBeInTheDocument();
  expect(await screen.findByText("legacy/classic-model")).toBeInTheDocument();
  expect(screen.queryByText("Model catalog")).not.toBeInTheDocument();
});
