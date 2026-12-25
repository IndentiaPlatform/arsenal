import { describe, expect, it } from "vitest";
import { toStateList, toStateSummary } from "./artifactory";

describe("federation monitoring answers", () => {
  it("folds the per-state counters of stateSummary into the dashboard totals", () => {
    const body = {
      federationStates: { HEALTHY: 3, READ_ONLY: 1, DELAYED: 2, PENDING_FS: 1, FULL_SYNC_RUNNING: 0, ERROR: 4, DISABLED: 1 },
    };
    expect(toStateSummary(body)).toEqual({ inSync: 3, lagging: 3, failing: 4, paused: 2, total: 12 });
    expect(toStateSummary({ federationStates: {} })).toEqual({ inSync: 0, lagging: 0, failing: 0, paused: 0, total: 0 });
    // A body already in dashboard form passes through.
    expect(toStateSummary({ inSync: 1, total: 1 })).toEqual({ inSync: 1, total: 1 });
    expect(toStateSummary(null)).toEqual({});
  });

  it("reads the federations of stateList as rows, an array as is", () => {
    expect(toStateList({ federations: [] })).toEqual([]);
    expect(toStateList({ federations: [{ localKey: "libs", state: "HEALTHY" }] })).toMatchObject([{ repoKey: "libs", status: "HEALTHY" }]);
    expect(toStateList([{ repoKey: "npm", status: "ERROR" }])).toMatchObject([{ repoKey: "npm", status: "ERROR" }]);
    expect(toStateList(null)).toEqual([]);
  });
});
