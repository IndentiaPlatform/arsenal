import { describe, expect, it } from "vitest";

/**
 * Under a sub-path deployment (VITE_API_BASE=/arsenal) every backend URL the
 * browser loads must carry the prefix. request() adds it; a raw `*Paths.x`
 * used as an href, a download URL or a health/session endpoint does not, and
 * then hits the shared host's root (404). Such uses must go through buildUrl.
 */
const sources = import.meta.glob(["../**/*.{ts,tsx}", "!../api/**", "!../mocks/**", "!../**/*.test.{ts,tsx}"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

describe("backend paths outside the API layer", () => {
  it("go through buildUrl", () => {
    expect(Object.keys(sources).length).toBeGreaterThan(50);
    const offenders: string[] = [];
    for (const [file, text] of Object.entries(sources)) {
      text.split("\n").forEach((line, i) => {
        if (/\b[a-zA-Z]+Paths\.[a-zA-Z]+/.test(line) && !line.includes("buildUrl(")) offenders.push(`${file}:${i + 1}: ${line.trim()}`);
      });
    }
    expect(offenders).toEqual([]);
  });
});
