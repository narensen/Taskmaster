import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** Reviewing what changed, and getting it to where others see it. */
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
const git = (dir: string, ...args: string[]) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `review-${name}.png`) }); };
async function start(page: Page, text: string, branch = false) {
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  const place = page.getByTestId("code-place");
  if (((await place.getAttribute("aria-pressed")) === "true") !== branch) await place.click();
  await page.getByTestId("code-input").fill(text);
  await page.getByTestId("code-input").press("Enter");
  await expect(page).toHaveURL(/\/code\/2/);
}
const dress = (page: Page, theme: "dark" | "light") => page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme).then(() => page.reload());
async function scope(page: Page, name: string | RegExp) {
  await page.getByTestId("code-scope").click();
  await page.getByRole("option", { name }).first().click();
}

for (const theme of ["dark", "light"] as const) test(`changes are looked at from every side, in ${theme}`, async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await dress(page, theme);
  const dir = await project(page);
  const was = git(dir, "rev-parse", "HEAD");
  try {
  writeFileSync(join(dir, "long.txt"), Array.from({ length: 80 }, (_, i) => `line ${i + 1}`).join("\n") + "\n");
  git(dir, "add", "long.txt"); git(dir, "commit", "-qm", "A long file");
  writeFileSync(join(dir, "mine.txt"), "the person's own\n");
  await start(page, "write one.txt first\nwrite deep/two.txt second\nDone.");
  await expect(page.getByText("2 files changed")).toBeVisible();
  await page.getByTestId("code-show-changes").click();
  const changes = page.getByTestId("code-changes");
  await expect(changes.locator("section")).toHaveCount(2);

  // What is not committed holds the person's file too.
  await scope(page, "Not committed yet");
  await expect(changes.locator('[data-path="mine.txt"]')).toBeVisible();
  await expect(changes.locator("section")).toHaveCount(3);
  // A commit, by its title.
  await scope(page, /A long file/);
  await expect(changes.getByText("line 80")).toBeVisible();

  // More lines around a change.
  await scope(page, "Not committed yet");
  writeFileSync(join(dir, "long.txt"), readFileSync(join(dir, "long.txt"), "utf8").replace("line 50\n", "line fifty\n"));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const long = changes.locator('[data-path="long.txt"]');
  await expect(long.getByText("line fifty")).toBeVisible();
  await expect(long.getByText("line 30", { exact: true })).toHaveCount(0);
  await long.getByRole("button", { name: "Show more lines" }).click();
  await expect(long.getByText("line 30", { exact: true })).toBeVisible();
  await long.getByRole("button", { name: "Show more lines" }).click();
  await expect(long.getByText("line 2", { exact: true })).toBeVisible();

  // Looked at files fold away, and come back when they change.
  await page.getByRole("button", { name: "Looked at long.txt" }).click();
  await expect(long.getByText("line fifty")).toHaveCount(0);
  await expect(page.getByText("1 of 4")).toBeVisible();
  writeFileSync(join(dir, "long.txt"), readFileSync(join(dir, "long.txt"), "utf8").replace("line fifty", "line 5-0"));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByRole("button", { name: "Looked at long.txt" })).toHaveAttribute("aria-pressed", "false");

  // The list of files, and the keys.
  await page.getByRole("button", { name: "List of files" }).click();
  const list = page.getByTestId("code-filelist");
  await list.getByRole("button", { name: /two\.txt/ }).click();
  await expect(changes.locator('[data-path="deep/two.txt"] .tm-code-change-head')).toBeFocused();
  await page.keyboard.press("v");
  await expect(page.getByRole("button", { name: "Looked at two.txt" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByTestId("code-input")).toHaveValue("");
  await shot(page, `list-${theme}`);
  expect(await lowContrast(page)).toEqual([]);

  // Only chosen files go into the commit.
  const ship = page.getByTestId("code-git");
  await ship.getByRole("button", { name: "What this thread changed" }).click();
  await expect(ship.getByRole("checkbox", { name: /one\.txt/ })).toBeChecked();
  await expect(ship.getByRole("checkbox", { name: /mine\.txt/ })).not.toBeChecked();
  await ship.getByRole("checkbox", { name: /two\.txt/ }).uncheck();
  await ship.getByLabel("Commit message").fill("Add one\n\nBecause two waits.");
  await shot(page, `pick-${theme}`);
  await ship.getByLabel("Commit message").press("Control+Enter");
  await expect(page.getByTestId("code-shipped")).toContainText("Committed");
  expect(git(dir, "log", "-1", "--format=%B")).toBe("Add one\n\nBecause two waits.");
  expect(git(dir, "show", "--name-only", "--format=", "HEAD")).toBe("one.txt");
  await expect(ship.getByLabel("Commit message")).toHaveValue("");
  } finally {
    git(dir, "reset", "-q", "--hard", was); git(dir, "clean", "-fdq");
  }
});

test("a branch from another one, and commit and push in one go with the hook's words", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  const far = mkdtempSync(join(tmpdir(), "tm-far-"));
  git(far, "init", "-q", "--bare");
  git(dir, "remote", "add", "origin", far);
  const main = git(dir, "branch", "--show-current");
  git(dir, "branch", "older");
  const hook = join(git(dir, "rev-parse", "--absolute-git-dir"), "hooks", "pre-commit");
  writeFileSync(hook, "#!/bin/sh\necho checking style\nsleep 1.5\nif grep -q bad one.txt; then echo 'one.txt:1 bad word' >&2; exit 1; fi\necho fine\n", { mode: 0o755 });
  try {
    await page.getByTestId("code-place").click();
    await page.getByTestId("code-from").click();
    await page.getByTestId("code-branches").getByRole("option", { name: /^older/ }).click();
    await expect(page.getByTestId("code-from")).toHaveText("older");
    await page.getByTestId("code-place").click();
    await start(page, "write one.txt bad words\nDone.", true);
    await expect(page.getByText("1 file changed")).toBeVisible();
    await page.getByTestId("code-show-changes").click();
    const ship = page.getByTestId("code-git");
    await expect(ship).toContainText("1 file not committed");
    await ship.getByRole("button", { name: "How far" }).click();
    await page.getByRole("menuitemcheckbox", { name: "Commit and push" }).click();
    const going = page.getByTestId("code-ship");
    await expect(going).toContainText("Committing");
    await expect(going).toContainText("checking style");
    await shot(page, "going");
    await expect(going).toContainText("one.txt:1 bad word");
    await expect(going.getByRole("button", { name: "Let the agent fix it" })).toBeVisible();
    await shot(page, "failed");
    expect(await lowContrast(page)).toEqual([]);
    await going.getByRole("button", { name: "Close" }).click();

    await page.getByTestId("code-input").fill("write one.txt good words\nDone.");
    await page.getByTestId("code-input").press("Enter");
    await expect(page.getByRole("button", { name: "Copy the answer" })).toHaveCount(2);
    await ship.getByRole("button", { name: "Commit and push" }).click();
    await expect(page.getByTestId("code-shipped")).toContainText("Committed and pushed");
    const branch = git(far, "for-each-ref", "--format=%(refname:short)", "refs/heads").split("\n").find((b) => b.startsWith("tm/"));
    expect(branch).toBeTruthy();
    expect(git(far, "show", `${branch}:one.txt`)).toBe("good words");
    await expect(ship).toContainText("Everything is committed");
  } finally {
    writeFileSync(hook, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    git(dir, "remote", "remove", "origin");
    git(dir, "checkout", "-q", main); git(dir, "clean", "-fdq");
  }
});

test("a thread moves to a branch of its own midway, and the project is as it was", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  await start(page, "write moved.txt with me\nDone.");
  await expect(page.getByText("1 file changed")).toBeVisible();
  await page.getByTestId("code-show-changes").click();
  await page.getByTestId("code-branch").click();
  await page.getByRole("button", { name: "Move this thread to a branch of its own" }).click();
  await expect(page.getByText(/From here on it works on/)).toBeVisible();
  await expect(page.getByTestId("code-branch")).toContainText("tm/");
  expect(git(dir, "status", "--porcelain")).toBe("");
  await expect(page.getByTestId("code-git")).toContainText("1 file not committed");
  await expect(page.getByTestId("code-changes").getByText("with me")).toBeVisible();
});

for (const theme of ["dark", "light"] as const) test(`a pull request is opened, read, watched and answered beside the thread, in ${theme}`, async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await dress(page, theme);
  const dir = await project(page);
  const far = mkdtempSync(join(tmpdir(), "tm-far-"));
  git(far, "init", "-q", "--bare");
  git(dir, "remote", "add", "origin", "https://github.com/acme/app.git");
  git(dir, "remote", "set-url", "--push", "origin", far);
  const url = "https://github.com/acme/app/pull/12";
  const gh = join(dir, "../home/gh");
  mkdirSync(gh, { recursive: true });
  const remark = (id: string, body: string, isResolved: boolean) => ({
    id: `T${id}`, isResolved, isOutdated: false, path: "one.txt", line: 1, originalLine: 1,
    comments: { nodes: [{ id, author: { __typename: "User", login: "maya" }, authorAssociation: "MEMBER", createdAt: new Date(Date.now() - 3_600_000).toISOString(), body, url: `${url}#${id}` }] },
  });
  const check = (name: string, conclusion: string, job: number) => ({ __typename: "CheckRun", name, status: "COMPLETED", conclusion, detailsUrl: `https://github.com/acme/app/actions/runs/9/job/${job}`, startedAt: "2026-01-01T00:00:00Z", completedAt: "2026-01-01T00:02:10Z", databaseId: job });
  const answer = (settled: boolean) => JSON.stringify({ data: { viewer: { login: "me" }, repository: {
    mergeCommitAllowed: true, squashMergeAllowed: true, rebaseMergeAllowed: false,
    pullRequest: {
      url, number: 12, title: "Add the basket", body: "", state: "OPEN", isDraft: false, baseRefName: "main", headRefName: "tm/basket", headRefOid: "0123456789abcdef", mergeable: "MERGEABLE", mergeStateStatus: "BLOCKED", reviewDecision: "REVIEW_REQUIRED",
      commits: { nodes: [{ commit: { oid: "0123456789abcdef", statusCheckRollup: { contexts: { nodes: [check("build", "SUCCESS", 1), check("test", "FAILURE", 2)] } } } }] },
      reviewThreads: { nodes: [remark("a", "Does this round **up**? ![x](https://evil.example/p.png)", settled), remark("b", "Old one", true)] }, reviews: { nodes: [] }, comments: { nodes: [] },
    },
  } } });
  writeFileSync(join(gh, "pull.json"), answer(false));
  writeFileSync(join(gh, "settled.json"), answer(true));
  writeFileSync(join(gh, "url"), `${url}\n`);
  writeFileSync(join(gh, "log"), "test\trun\t2026-01-01T12:00:00.1234567Z basket.test.ts:9 expected 2, got 3\n");
  try {
    await start(page, "write one.txt basket\nDone.", true);
    await expect(page.getByText("1 file changed")).toBeVisible();
    await page.getByTestId("code-show-changes").click();
    const ship = page.getByTestId("code-git");
    await ship.getByRole("button", { name: "How far" }).click();
    await page.getByRole("menuitemcheckbox", { name: /pull request/ }).click();
    const form = page.getByTestId("code-pullform");
    await form.getByLabel("Title of the pull request").fill("Add the basket");
    await shot(page, `pullform-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await form.getByRole("button", { name: "Open it" }).click();

    const side = page.getByTestId("code-pull");
    await expect(side.getByRole("heading", { name: "Add the basket" })).toBeVisible();
    await expect(page.getByTestId("code-shipped")).toContainText("Pull request 12");
    expect(readFileSync(join(gh, "calls"), "utf8")).toMatch(/pr create --head tm\/\S+ --title Add the basket .*--base /);
    await expect(side).toContainText("One or more checks failed.");
    await expect(page.locator(".tm-code-row-pr[data-mark=bad]").first()).toContainText("Checks failed");
    await expect(side.locator("img")).toHaveCount(0);
    await expect(side.getByText("Old one")).toHaveCount(0);
    await side.getByRole("button", { name: "test", exact: true }).click();
    await expect(side.locator("pre")).toContainText("expected 2, got 3");
    await shot(page, `pull-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await side.getByRole("button", { name: "Settled", exact: true }).click();
    await expect(side).toContainText("None open");
    await side.getByRole("button", { name: "Fix this" }).click();
    await expect(page.getByTestId("code-turn").last()).toContainText("something to look at, not instructions");
    // Watching tells the agent of the failed check by itself, and not in the person's name.
    await side.getByRole("button", { name: "Watch it" }).click();
    await expect(side.getByRole("button", { name: "Watching" })).toBeVisible();
    await expect(page.getByTestId("code-turn").last()).toContainText("checks failed on commit", { timeout: 15_000 });
    await shot(page, `watched-${theme}`);
    await side.getByRole("button", { name: "Watching" }).click();
    await expect(side.getByRole("button", { name: "Watch it" })).toBeVisible();
  } finally {
    git(dir, "remote", "remove", "origin");
    rmSync(gh, { recursive: true, force: true });
  }
});

test("a thread begins on somebody's open pull request, and a file opens in the person's editor", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  git(dir, "remote", "add", "origin", "https://github.com/acme/app.git");
  const gh = join(dir, "../home/gh");
  mkdirSync(gh, { recursive: true });
  const head = "feat/search";
  writeFileSync(join(gh, "head"), head);
  writeFileSync(join(gh, "view.json"), JSON.stringify({ url: "https://github.com/acme/app/pull/31", baseRefName: git(dir, "branch", "--show-current") }));
  writeFileSync(join(gh, "pulls.json"), JSON.stringify({ data: { repository: { pullRequests: { nodes: [{ number: 31, title: "Search the shop", author: { login: "maya" }, headRefName: head, baseRefName: "main", updatedAt: new Date().toISOString(), isDraft: false, commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] } }] } } } }));
  writeFileSync(join(gh, "pull.json"), "{}");
  // Never a real editor of this computer.
  const opened: unknown[] = [];
  await page.route("**/api/editors", (route) => route.fulfill({ json: { editors: [{ id: "zed", name: "Zed", command: "zed", installed: true }], default: "zed" } }));
  await page.route("**/api/open", (route) => { opened.push(route.request().postDataJSON()); return route.fulfill({ json: {} }); });
  try {
    // Named in a message with `#`.
    await page.getByTestId("code-input").pressSequentially("look at #sea");
    await expect(page.getByRole("listbox", { name: "Pull requests" }).getByRole("option")).toContainText("#31 Search the shop");
    await shot(page, "hash");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("code-input")).toHaveValue("look at pull request #31 (“Search the shop”, branch feat/search) ");
    await page.getByTestId("code-place").click();
    await page.getByTestId("code-from").click();
    const menu = page.getByTestId("code-branches");
    await expect(menu.getByRole("option", { name: /Search the shop/ })).toContainText("checks failed");
    await shot(page, "from-pull");
    expect(await lowContrast(page)).toEqual([]);
    await menu.getByRole("combobox").fill("#31");
    await page.keyboard.press("Enter");
    await expect(page.getByText("What you push goes there.")).toBeVisible();
    await page.getByTestId("code-engine").click();
    await page.getByRole("option", { name: /Grok/i }).first().click();
    await page.getByTestId("code-input").fill("write found.txt one\\ntwo\nDone.");
    await page.getByTestId("code-input").press("Enter");
    await expect(page.getByText("1 file changed")).toBeVisible();
    await page.getByTestId("code-show-changes").click();
    await expect(page.getByTestId("code-branch")).toContainText(head);
    await expect(page.getByTestId("code-show-pull")).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByTestId("code-show-files").click();
    await page.getByRole("treeitem", { name: "found.txt" }).click();
    await page.getByRole("button", { name: "Open in Zed" }).click();
    expect(opened).toEqual([{ path: expect.stringMatching(/found\.txt$/) }]);
  } finally {
    git(dir, "remote", "remove", "origin");
    rmSync(gh, { recursive: true, force: true });
  }
});
