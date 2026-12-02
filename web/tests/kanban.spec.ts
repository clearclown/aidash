import { expect, test } from "@playwright/test";
import { setup } from "./collaboration-fixture";

test("a saved Graph View link opens the Node Kanban", async ({ page }) => {
  await setup(page, { subject: true, locale: "en-US" });
  await page.goto("/graph?channel=thread-one&focus=retired");
  await expect(page).toHaveURL(/\/kanban$/);
  await expect(
    page.getByRole("heading", { name: "Kanban", exact: true }),
  ).toBeVisible();
});
