import { test, expect } from "@playwright/test";

test("create, run, delete a job", async ({ page }) => {
  await page.goto("http://localhost:1420");
  await expect(page.getByRole("heading", { name: /schedule claude/i })).toBeVisible();

  await page.getByRole("link", { name: /create your first job/i }).click();
  await page.getByLabel(/name/i).fill("e2e-test");
  await page.getByRole("tab", { name: /custom/i }).click();
  await page.locator("input.font-mono").fill("* * * * *");
  await page.getByLabel(/prompt/i).fill("hello from e2e");
  await page.getByRole("button", { name: /save/i }).click();

  await expect(page.getByText("e2e-test")).toBeVisible();
  await page.getByRole("button", { name: /run now/i }).click();

  await page.getByRole("link", { name: /history/i }).click();
  await expect(page.locator("table")).toBeVisible();

  await page.getByRole("link", { name: /^e2e-test/ }).click();
  await page.getByRole("button", { name: /delete/i }).click();
  page.on("dialog", d => d.accept());
});
