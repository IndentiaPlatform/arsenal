import { describe, expect, it } from "vitest";
import type { Activity } from "../api/containers";
import { activityDays } from "./Activity";

const until = Date.parse("2026-01-03T00:01:00Z");
const event = (action: string, at: string, detail = ""): Activity => ({
  org: "studio",
  repo: "server",
  actor: "worker",
  action,
  detail,
  time: Date.parse(at),
});
describe("OCI activity", () => {
  it("uses UTC boundaries and distinguishes manifest requests from layer traffic", () => {
    const data = activityDays(
      [
        event("pull", "2026-01-01T23:59:59Z"),
        event("pull", "2026-01-02T00:00:00Z"),
        event("push", "2026-01-02T23:59:59Z"),
        event("upload", "2026-01-02T23:59:59Z"),
        event("build", "2026-01-03T00:00:00Z"),
        event("mirror", "2026-01-03T00:00:00Z", "3"),
        event("restore", "2026-01-03T00:00:00Z"),
      ],
      2,
      until,
    );
    expect(data).toEqual([
      { date: "2026-01-02", pull: 1, push: 1, tag: 0, build: 0 },
      { date: "2026-01-03", pull: 0, push: 0, tag: 4, build: 1 },
    ]);
  });
  it("fills days without events with explicit zero counts", () => {
    const data = activityDays([], 90, until);
    expect(data).toHaveLength(90);
    expect(data[89]).toEqual({ date: "2026-01-03", pull: 0, push: 0, tag: 0, build: 0 });
  });
});
