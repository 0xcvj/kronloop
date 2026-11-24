import { describe, expect, it, vi } from "vitest";
import { QueryClient } from "@tanstack/react-query";
import { invalidateAfter } from "./invalidate";

describe("invalidateAfter memory-sleep-changed", () => {
  it("refreshes every memory query, health and the jobs list", async () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries");
    await invalidateAfter(qc, "memory-sleep-changed");
    const keys = spy.mock.calls.map(([f]) => JSON.stringify((f as { queryKey: unknown }).queryKey));
    expect(keys).toContain(JSON.stringify(["memory"]));
    expect(keys).toContain(JSON.stringify(["health"]));
    expect(keys).toContain(JSON.stringify(["jobs"]));
  });
});
