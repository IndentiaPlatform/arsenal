import { describe, expect, it } from "vitest";
import { format } from "./i18n";
import { en, nl } from "./messages";

describe("i18n", () => {
  it("interpolates variables", () => {
    expect(format("Hi {name} ({n})", { name: "Ada", n: 2 })).toBe("Hi Ada (2)");
    expect(format("Keep {missing}", {})).toBe("Keep {missing}");
  });
  it("nl has every en key", () => {
    expect(Object.keys(nl).sort()).toEqual(Object.keys(en).sort());
  });
});
