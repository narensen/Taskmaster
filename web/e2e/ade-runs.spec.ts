import { test, expect, CHOSEN, finishedRun } from "./fixtures";

test("New Run supports Direct Agent mode (no plan approval gate) and Worktree/Local workspace picker", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers,
    body: JSON.stringify({ roles: CHOSEN }),
  });

  await openFixture("/runs/new");
  await expect(page.getByTestId("mode-agent")).toBeVisible();
  await expect(page.getByTestId("mode-code")).toContainText("Swarm");
  await expect(page.getByTestId("workspace-picker")).toBeVisible();

  // Switching to Direct Agent hides the Auto-approve plan gate and replaces Master+Workers with single Agent picker.
  await page.getByTestId("mode-agent").click();
  await expect(page.getByTestId("direct-mode-note")).toBeVisible();
  await expect(page.getByTestId("agent-model-picker")).toBeVisible();
  await expect(page.getByTestId("master-model-picker")).toHaveCount(0);

  // Pick Worktree · Hold for PR option cleanly.
  await page.getByTestId("workspace-picker").click();
  await expect(page.getByTestId("workspace-popover")).toBeVisible();
  await page.getByTestId("workspace-hold-checkbox").check();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("workspace-picker")).toContainText("Worktree · PR");

  const sent = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/runs");
  await page.locator(".composer-input").click();
  await page.keyboard.type("Direct agent test edit");
  await page.keyboard.press("Enter");
  const reqBody = (await sent).postDataJSON() as Record<string, unknown>;
  expect(reqBody).toMatchObject({ mode: "agent", yes: true, workspace: "worktree", hold: true });

  await page.waitForURL(/\/runs\/run-/);
  await expect(page.getByTestId("run-headline")).toBeVisible();

  // Reset global mode back to Auto for sibling specs.
  await openFixture("/runs/new");
  await page.getByTestId("mode-auto").click();
});

test("RunView wires interactive agent questions, Swarm lens, and checkpoint-backed fork", async ({ openFixture, page, daemon }) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  await finishedRun(fixture, "ade-features-run", "Plan this small product quickly. A small dashboard.");

  // Stub pending interaction + resolution + swarm spawn + fork request inspection.
  let interactionAnswered = false;
  let repliedValue: string | null = null;
  let forkPayload: Record<string, unknown> | null = null;
  let swarmAdded: Record<string, unknown> | null = null;

  await page.route(/\/api\/interactions(?:\/|\?|$)/, async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (req.method() === "POST") {
      const body = req.postDataJSON() as { value: string };
      repliedValue = body.value;
      interactionAnswered = true;
      return route.fulfill({ json: { ok: true, id: url.pathname.split("/").pop(), kind: "question", run: "ade-features-run" } });
    }
    return route.fulfill({
      json: {
        interactions: interactionAnswered
          ? []
          : [
              {
                id: "int-e2e-1",
                run: "ade-features-run",
                kind: "question",
                prompt: "Which chart theme should the dashboard use?",
                options: ["Monochrome", "Minimal Grid"],
              },
            ],
      },
    });
  });

  await page.route("**/api/runs/ade-features-run/swarm", async (route) => {
    const req = route.request();
    if (req.method() === "POST") {
      swarmAdded = req.postDataJSON() as Record<string, unknown>;
      return route.fulfill({
        json: {
          title: "UI Swarm",
          workers: {
            "charts-helper": {
              name: "charts-helper",
              role: "swarm",
              harness: "grok",
              workspace: "worktree",
              branch: "tm-swarm/ade-features-run/charts-helper",
              merged: false,
              state: "done",
              tokens: 120,
              summary: "Checked chart module",
              updated_at: new Date().toISOString(),
            },
          },
          posts: [{ seq: 1, author: "person", message: "Assigned @charts-helper", at: new Date().toISOString() }],
        },
      });
    }
    return route.fulfill({ json: { workers: {}, posts: [] } });
  });

  await page.route("**/api/runs/ade-features-run/checkpoints", async (route) => {
    return route.fulfill({
      json: {
        checkpoints: [
          {
            sha: "1234567890abcdef1234567890abcdef12345678",
            short_sha: "1234567",
            kind: "turn",
            label: "Turn 1 snapshot",
          },
        ],
      },
    });
  });

  await page.route("**/api/runs/ade-features-run/fork", async (route) => {
    forkPayload = route.request().postDataJSON() as Record<string, unknown>;
    return route.fulfill({ status: 202, json: { id: "ade-features-run", forked_from: "ade-features-run" } });
  });

  await openFixture("/runs/ade-features-run");

  // 1. Interaction card answers pending agent question.
  const qCard = page.getByTestId("interaction-card-question");
  await expect(qCard).toBeVisible();
  await expect(qCard).toContainText("Which chart theme should the dashboard use?");
  await qCard.getByRole("button", { name: "Monochrome" }).click();
  await expect.poll(() => repliedValue).toBe("Monochrome");
  await expect(qCard).toHaveCount(0);

  // 2. Swarm lens spawns optional worker on demand.
  await page.getByTestId("lens-swarm").click();
  await expect(page.getByTestId("swarm-lens")).toBeVisible();
  await page.getByTestId("swarm-add-toggle").click();
  await page.getByTestId("swarm-worker-name").fill("charts-helper");
  await page.getByTestId("swarm-worker-brief").fill("Audit dashboard components");
  await page.getByTestId("swarm-worker-submit").click();
  await expect.poll(() => swarmAdded).toMatchObject({ action: "add", name: "charts-helper" });
  await expect(page.getByTestId("swarm-worker-charts-helper")).toBeVisible();

  // 3. Telemetry checkpoint click arms checkpoint_sha in forkRun payload.
  await page.getByTestId("lens-telemetry").click();
  await expect(page.getByTestId("telemetry-lens")).toBeVisible();
  await page.locator(".checkpoint-node").first().click();
  await expect(page.getByTestId("fork-selected-checkpoint")).toContainText("1234567");
  await page.getByTestId("fork-run-btn").click();
  await expect.poll(() => forkPayload).toMatchObject({ checkpoint_sha: "1234567890abcdef1234567890abcdef12345678" });
});
