import { test, expect } from "./fixtures";

interface Paper {
  arxiv_id: string;
  title: string;
  authors: string[];
  summary: string;
  abs_url: string;
  published: string | null;
}

interface LibraryRequest {
  action: "list" | "search" | "save" | "export";
  query?: string;
  online?: boolean;
  ids?: string[];
}

interface RoutineBody {
  name?: string;
  kind?: string;
  schedule?: string;
  prompt?: string;
  bot_id?: string;
  mode?: string;
  enabled?: boolean;
  notify?: boolean;
}

const SAVED_PAPER: Paper = {
  arxiv_id: "1706.03762",
  title: "Attention Is All You Need",
  authors: ["Ashish Vaswani", "Noam Shazeer"],
  summary: "A transformer architecture based only on attention mechanisms.",
  abs_url: "https://arxiv.org/abs/1706.03762",
  published: "2017-06-12T00:00:00Z",
};

const FOUND_PAPER: Paper = {
  arxiv_id: "2005.11401",
  title: "Retrieval-Augmented Generation for Knowledge-Intensive NLP Tasks",
  authors: ["Patrick Lewis", "Ethan Perez"],
  summary: "Combines a pretrained sequence-to-sequence model with a dense vector index of Wikipedia.",
  abs_url: "https://arxiv.org/abs/2005.11401",
  published: "2020-05-22T00:00:00Z",
};

test("research workspace searches offline, opts into online search and saves after confirmation", async ({ open, page }) => {
  const requests: LibraryRequest[] = [];
  let saved = [SAVED_PAPER];

  await page.route("**/api/research/library", async (route) => {
    const body = route.request().postDataJSON() as LibraryRequest;
    requests.push(body);
    if (body.action === "list") {
      await route.fulfill({ json: { papers: saved } });
      return;
    }
    if (body.action === "search") {
      if (body.online) {
        await route.fulfill({ json: { papers: [FOUND_PAPER] } });
        return;
      }
      const query = (body.query ?? "").toLowerCase();
      const matches = saved.filter((paper) =>
        `${paper.title} ${paper.summary} ${paper.authors.join(" ")} ${paper.arxiv_id}`
          .toLowerCase()
          .includes(query),
      );
      await route.fulfill({ json: { papers: matches } });
      return;
    }
    if (body.action === "save") {
      const ids = body.ids ?? [];
      if (!ids.includes(FOUND_PAPER.arxiv_id)) {
        await route.fulfill({ status: 400, json: { error: "missing id" } });
        return;
      }
      saved = [...saved, FOUND_PAPER];
      await route.fulfill({ json: { papers: saved } });
      return;
    }
    if (body.action === "export") {
      const selected = body.ids
        ? saved.filter((paper) => body.ids!.includes(paper.arxiv_id))
        : saved;
      const markdown =
        "# Citations\n\n" +
        selected.map((paper, index) => `${index + 1}. ${paper.title}. arXiv:${paper.arxiv_id}.`).join("\n");
      await route.fulfill({ json: { papers: selected, markdown } });
      return;
    }
    await route.fulfill({ status: 400, json: { error: "unknown action" } });
  });

  await page.route("**/api/computer/routines", async (route) => {
    if (route.request().method() === "GET") {
      await route.fulfill({ json: { routines: [] } });
      return;
    }
    await route.continue();
  });

  await open("/research");
  await expect(page.getByRole("heading", { level: 1, name: "Research" })).toBeVisible();
  await expect(page.getByTestId(`library-paper-${SAVED_PAPER.arxiv_id}`)).toBeVisible();
  await expect(page.getByTestId(`library-paper-${SAVED_PAPER.arxiv_id}`)).toContainText("arXiv:1706.03762");
  await expect.poll(() => requests.some((request) => request.action === "list")).toBe(true);

  await page.getByLabel("Search saved papers").fill("attention");
  await page.getByRole("button", { name: "Search library" }).click();
  await expect(page.getByText(/Showing offline matches for/)).toBeVisible();
  await expect
    .poll(() => requests.find((request) => request.action === "search" && request.query === "attention"))
    .toMatchObject({ action: "search", query: "attention", online: false });

  const searchArxiv = page.getByRole("button", { name: "Search arXiv online" });
  await expect(searchArxiv).toBeDisabled();
  const allowOnline = page.getByRole("checkbox", { name: "Allow online arXiv requests" });
  await expect(allowOnline).not.toBeChecked();
  await page.getByLabel("arXiv query").fill("retrieval");
  await allowOnline.check();
  await expect(searchArxiv).toBeEnabled();
  await searchArxiv.click();
  await expect(page.getByTestId(`discover-paper-${FOUND_PAPER.arxiv_id}`)).toBeVisible();
  await expect.poll(() => requests.at(-1)).toMatchObject({
    action: "search",
    query: "retrieval",
    online: true,
  });

  await page
    .getByRole("checkbox", { name: `Select ${FOUND_PAPER.title} from arXiv results` })
    .check();
  await page.getByRole("button", { name: /Save selected/ }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText("No PDFs are downloaded");
  const beforeCancel = requests.length;
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toBeHidden();
  expect(requests.length).toBe(beforeCancel);
  expect(requests.some((request) => request.action === "save")).toBe(false);

  await page.getByRole("button", { name: /Save selected/ }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Save papers" }).click();
  await expect
    .poll(() => requests.find((request) => request.action === "save"))
    .toMatchObject({
      action: "save",
      ids: [FOUND_PAPER.arxiv_id],
      online: true,
    });
  await expect(page.getByRole("button", { name: "Save selected", exact: true })).toBeVisible();

  await page.getByRole("button", { name: "Clear" }).click();
  await expect(page.getByTestId(`library-paper-${FOUND_PAPER.arxiv_id}`)).toBeVisible();

  await page
    .getByRole("checkbox", { name: `Select ${FOUND_PAPER.title} from saved library` })
    .check();
  await page.getByRole("button", { name: "Export citations" }).click();
  await expect
    .poll(() => requests.find((request) => request.action === "export"))
    .toMatchObject({ action: "export", ids: [FOUND_PAPER.arxiv_id] });
  await expect(page.getByTestId("research-export-markdown")).toContainText(
    `arXiv:${FOUND_PAPER.arxiv_id}`,
  );

  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    const main = page.locator(".page.research-page");
    expect(await main.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
  }
});

test("scheduling an arXiv research routine requires confirmation and instructs the bot to keep outreach local", async ({ open, page }) => {
  const routines: Record<string, unknown>[] = [];
  let createBody: RoutineBody | null = null;

  await page.route("**/api/research/library", async (route) => {
    await route.fulfill({ json: { papers: [] } });
  });

  await page.route("**/api/computer/routines", async (route) => {
    if (route.request().method() === "GET") {
      await route.fulfill({ json: { routines } });
      return;
    }
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as RoutineBody;
      createBody = body;
      const routine = {
        id: "rt-research-test",
        name: body.name ?? "arXiv research",
        kind: body.kind ?? "cron",
        schedule: body.schedule ?? "weekdays",
        prompt: body.prompt ?? "",
        bot_id: body.bot_id ?? "taskmaster-pa",
        mode: body.mode ?? "virtual",
        created_by: "user",
        enabled: body.enabled ?? true,
        notify: body.notify ?? true,
        run_count: 0,
        next_run_at: "2026-12-21T09:00:00Z",
      };
      routines.unshift(routine);
      await route.fulfill({ json: { routine } });
      return;
    }
    await route.continue();
  });

  await open("/research");
  await expect(page.getByText("No scheduled research routines yet.")).toBeVisible();

  await page.getByLabel("Routine name").fill("Monday transformer digest");
  await page.getByLabel("Research topic").fill("efficient transformers");
  await page.getByRole("combobox", { name: "Schedule" }).selectOption("weekly");
  await page.getByRole("button", { name: "Schedule research routine" }).click();

  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("Monday transformer digest");
  await expect(dialog).toContainText("efficient transformers");
  await expect(dialog).toContainText("never send email or messages automatically");
  expect(createBody).toBeNull();

  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toBeHidden();
  expect(createBody).toBeNull();

  await page.getByRole("button", { name: "Schedule research routine" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Create routine" }).click();
  await expect.poll(() => createBody).not.toBeNull();
  expect(createBody).toMatchObject({
    name: "Monday transformer digest",
    kind: "cron",
    schedule: "weekly",
    bot_id: "taskmaster-pa",
    mode: "virtual",
    enabled: true,
    notify: true,
  });
  expect(createBody!.prompt).toContain("efficient transformers");
  expect(createBody!.prompt).toMatch(/Do not send email, messages/i);
  await expect(page.getByTestId("research-routine-rt-research-test")).toContainText(
    "Monday transformer digest",
  );
});
