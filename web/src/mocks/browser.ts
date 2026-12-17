import { http, HttpResponse } from "msw";
import { API_PREFIXES } from "../api/prefixes";
import { setupWorker } from "msw/browser";
import { handlers } from "./handlers";

export const worker = setupWorker(
  ...handlers,
  ...API_PREFIXES.map((prefix) =>
    http.all(prefix + "/*", () =>
      HttpResponse.json({ message: "Operation unavailable in demo mode" }, { status: 501 }),
    ),
  ),
);
