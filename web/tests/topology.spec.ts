import { test, expect, type Page } from "@playwright/test";
import { setup } from "./collaboration-fixture";
const member = (id: string) => ({
  id,
  agent: id + "@1",
  role: id + " role",
  tools: ["read"],
  why: "Expertise",
});
const doc = {
  participants: [member("writer"), member("reviewer")],
  threads: [
    {
      id: "handover",
      participants: ["writer", "reviewer"],
      writers: ["writer", "reviewer"],
      ask: [],
      pass: [["writer", "reviewer"]],
      why: "Independent review",
    },
  ],
  shape: { chain: ["writer", "reviewer"], why: "Serial review" },
  entry_points: ["writer"],
  exit_points: ["reviewer"],
  why_entry_exit: "Publish after review",
};
const snapshot = {
  conducted: true,
  conductor: {
    state: "awake",
    model: null,
    cost_nanocredits: 0,
    goal: { goal: "Publish findings" },
  },
  participants: [
    {
      id: "writer",
      state: "awake",
      current_work: { id: "t", title: "Draft report", status: "RUNNING" },
      cost_nanocredits: 12,
      open_questions: 1,
    },
  ],
  topology: { revision: 1, document: doc },
  can_write: true,
  thread_ids: { handover: "nested" },
};
async function open(page: Page) {
  await setup(page, {
    subject: true,
    locale: "en-US",
    threadCard: { card_number: 17, conducted: true },
  });
  await page.route("**/api/threads/thread-one/topology", (r) =>
    r.fulfill({ json: snapshot }),
  );
  await page.goto("/collaboration?channel=thread-one");
  await page.getByRole("tab", { name: "Graph View" }).click();
}
test("Thread URL opens its Card, regions, work, reasons and linked Thread", async ({
  page,
}) => {
  await open(page);
  await expect(page.getByText("T-17", { exact: true })).toBeVisible();
  await expect(
    page.getByText("Publish findings", { exact: false }),
  ).toBeVisible();
  await page
    .getByRole("list", { name: "Participant lanes" })
    .getByRole("button", { name: "writer" })
    .click();
  await expect(page.getByText("writer role", { exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Open Thread" })).toHaveAttribute(
    "href",
    "/collaboration?channel=nested",
  );
});
test("replay steps from before the team and drops frames when access changes", async ({
  page,
}) => {
  await open(page);
  let denied = false;
  await page.route("**/api/threads/thread-one/topology/history", (r) =>
    denied
      ? r.fulfill({ status: 403, json: { error: "forbidden" } })
      : r.fulfill({
          json: {
            started_at: "2026-01-01T00:00:00Z",
            initial: { ...snapshot, topology: null },
            events: [
              {
                id: "e",
                kind: "topology_update",
                at: "2026-01-01T00:00:10Z",
                summary: "Team assembled",
                request: "Bring in a reviewer",
                reasons: ["Review before delivery"],
                snapshot,
              },
            ],
            next_cursor: null,
          },
        }),
  );
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  await expect(page.getByRole("slider")).toBeVisible();
  await expect(
    page.getByRole("list", { name: "Participant lanes" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Next event" }).click();
  await expect(page.getByText("Bring in a reviewer")).toBeVisible();
  await expect(page.getByText("Review before delivery")).toBeVisible();
  denied = true;
  await expect(page.getByText("Bring in a reviewer")).toHaveCount(0);
});
test("editor reapplies onto a newer revision before sending one reasoned message", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("button", { name: "Edit topology" }).click();
  const field = page.getByLabel("Topology document");
  const edited = JSON.parse(await field.inputValue());
  edited.participants[0].role = "Coordinate delivery";
  await field.fill(JSON.stringify(edited));
  const send = page.getByRole("button", { name: "Send Topology Request" });
  await expect(send).toBeDisabled();
  await page
    .getByLabel("Reason for the request")
    .fill("Coordinate the deadline");
  const latest = structuredClone(snapshot);
  latest.topology.revision = 2;
  latest.topology.document.participants[1].why = "New review requirement";
  await page.route("**/api/threads/thread-one/topology", (r) =>
    r.fulfill({ json: latest }),
  );
  const posts: Record<string, unknown>[] = [];
  await page.route("**/api/threads/thread-one/topology/requests", (r) => {
    posts.push(r.request().postDataJSON());
    return r.fulfill({ json: {} });
  });
  await send.click();
  await expect(
    page.getByRole("alert").filter({ hasText: "latest revision" }),
  ).toBeVisible();
  expect(posts).toHaveLength(0);
  expect(JSON.parse(await field.inputValue()).participants[1].why).toBe(
    "New review requirement",
  );
  await send.click();
  await expect(field).toHaveCount(0);
  expect(posts).toHaveLength(1);
  expect(posts[0]).toMatchObject({
    expected_revision: 2,
    reason: "Coordinate the deadline",
  });
});
test("save the current revision as a Registry draft", async ({ page }) => {
  await open(page);
  let payload: unknown;
  await page.route("**/api/threads/thread-one/topology/drafts", (r) => {
    payload = r.request().postDataJSON();
    return r.fulfill({ json: { id: "independent-review", version: "1.0.0" } });
  });
  await page
    .getByText("Save topology as draft", { exact: true })
    .first()
    .click();
  const form = page.locator("form").filter({
    has: page.getByRole("button", { name: "Save topology as draft" }),
  });
  await form.getByLabel("Name", { exact: true }).fill("Independent review");
  await form.getByLabel("Description").fill("For reports");
  await form.getByRole("button").click();
  await expect(form.getByRole("status")).toContainText(
    "independent-review@1.0.0",
  );
  expect(payload).toEqual({
    revision: 1,
    name: "Independent review",
    description: "For reports",
  });
});
