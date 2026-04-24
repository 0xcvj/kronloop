import { describe, it, expect } from "vitest";
import { humanize } from "./cron-humanize";

describe("humanize", () => {
  it("daily at a specific time", () => {
    // cronstrue v3 outputs "At 09:00" for "0 9 * * *"
    expect(humanize("0 9 * * *")).toMatch(/at 09:00/i);
  });
  it("weekly", () => {
    expect(humanize("0 9 * * 1")).toMatch(/monday/i);
  });
  it("invalid returns empty", () => {
    expect(humanize("not a cron")).toBe("");
  });
});
