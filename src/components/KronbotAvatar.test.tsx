import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { KronbotAvatar } from "./KronbotAvatar";
afterEach(cleanup);
it("KronbotAvatar initials", () => {
  render(<><KronbotAvatar name="Threads Writer" color="#CC3300" size={40} /><KronbotAvatar name="solo" color="#2E4A6E" size={24} /></>);
  expect(screen.getByText("TW")).toHaveStyle("background-color: rgb(204, 51, 0); color: rgb(255, 255, 255)");
  expect(screen.getByText("S")).toBeInTheDocument();
});
