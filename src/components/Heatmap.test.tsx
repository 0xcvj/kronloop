import { describe, expect, it } from "vitest";
import { localDayKey } from "./Heatmap";

describe("localDayKey", () => {
  it("uses the local date parts of the device", () => {
    expect(localDayKey(new Date(2026, 10, 27, 0, 30))).toBe("2026-11-27");
    expect(localDayKey(new Date(2026, 0, 5, 23, 59))).toBe("2026-01-05");
  });
});
