import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { MemoryDiff, diffCounts } from "./MemoryDiff";
afterEach(cleanup);
it("MemoryDiff colors added and removed lines", () => {
  render(<MemoryDiff diff={"--- before\n+++ after\n@@ -1 +1 @@\n-old\n+new\n context\n"} />);
  expect(screen.getByText("+new")).toHaveClass("text-green-700");
  expect(screen.getByText("-old")).toHaveClass("text-destructive");
  // File headers and hunk markers are not shown.
  expect(screen.queryByText("+++ after")).toBeNull();
  expect(screen.queryByText("@@ -1 +1 @@")).toBeNull();
});

it("MemoryDiff counts and colors memory lines that resemble headers", () => {
  const diff = "--- before\n+++ after\n@@ -1 +1 @@\n--- old note\n+++ new note\n";
  render(<MemoryDiff diff={diff} />);
  expect(screen.getByText("+++ new note")).toHaveClass("text-green-700");
  expect(screen.getByText("--- old note")).toHaveClass("text-destructive");
  expect(diffCounts(diff)).toEqual({ added: 1, removed: 1 });
});
