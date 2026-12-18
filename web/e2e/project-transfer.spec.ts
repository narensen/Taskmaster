import { expect } from "@playwright/test";
import { test } from "./fixtures";

test("project transfer explains how to configure hosts when no targets exist", async ({ page, open }) => {
  let calls = 0;
  await page.route("**/api/workspace/handoff", (route) => {
    calls++;
    expect(route.request().postDataJSON()).toEqual({ action: "targets" });
    return route.fulfill({ json: { targets: [] } });
  });
  await open("/connect#transfer");
  const panel = page.getByTestId("project-transfer");
  await expect(panel).toBeVisible();
  const setup = page.getByTestId("project-transfer-setup");
  await expect(setup).toBeVisible();
  await expect(setup).toContainText("~/.taskmaster/handoff-targets.json");
  await expect(setup).toContainText('"project": "/home/you/Taskmaster"');
  await expect(setup).toContainText('"name": "studio"');
  await expect(setup).toContainText('"host": "studio-ssh"');
  await expect(setup).toContainText('"script": "/home/you/Taskmaster/scripts/handoff/handoff.py"');
  await expect(setup).toContainText('"destination": "/home/you/projects/my-project"');
  await expect(setup).toContainText("SSH alias");
  await expect(setup).toContainText("absolute remote paths");
  await expect(panel).toContainText("Dirty projects are refused");
  await expect(panel).toContainText("ongoing tasks stay put");
  await expect(page.getByTestId("project-transfer-submit")).toHaveCount(0);
  expect(calls).toBe(1);
});

test("project transfer requires a target, explicit history confirmation, and reports the result", async ({ page, open }) => {
  const calls: unknown[] = [];
  await page.route("**/api/workspace/handoff", (route) => {
    const body = route.request().postDataJSON();
    calls.push(body);
    if (body.action === "targets") {
      return route.fulfill({
        json: {
          targets: [
            { name: "Studio", host: "studio-box", destination: "/srv/projects/shop" },
            { name: "Lab", host: "lab-ssh", destination: "/home/lab/shop" },
          ],
        },
      });
    }
    expect(body).toEqual({ action: "transfer", name: "Lab" });
    return route.fulfill({
      json: { commit: "0123456789abcdef0123456789abcdef01234567", destination: "/home/lab/shop" },
    });
  });

  await open("/connect");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("Studio");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("studio-box");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("/srv/projects/shop");

  const submit = page.getByTestId("project-transfer-submit");
  const confirm = page.getByTestId("project-transfer-confirm");
  await expect(submit).toBeDisabled();

  await page.getByTestId("project-transfer-target").selectOption("Lab");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("Lab");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("lab-ssh");
  await expect(page.getByTestId("project-transfer-selected")).toContainText("/home/lab/shop");
  const confirmLabel = page.locator("label.project-transfer-confirm");
  await expect(confirmLabel).toContainText("all committed history");
  await expect(confirmLabel).toContainText("lab-ssh");
  await expect(confirmLabel).toContainText("/home/lab/shop");
  await expect(page.getByTestId("project-transfer")).toContainText("Dirty projects are refused");
  await expect(page.getByTestId("project-transfer")).toContainText("Ongoing tasks stay put");
  await expect(submit).toBeDisabled();

  await confirm.check();
  await expect(submit).toBeEnabled();
  // Changing the target revokes the previous confirmation.
  await page.getByTestId("project-transfer-target").selectOption("Studio");
  await expect(confirm).not.toBeChecked();
  await expect(submit).toBeDisabled();
  await page.getByTestId("project-transfer-target").selectOption("Lab");
  await confirm.check();
  await submit.click();

  const result = page.getByTestId("project-transfer-result");
  await expect(result).toBeVisible();
  await expect(result).toContainText("0123456789abcdef0123456789abcdef01234567");
  await expect(result).toContainText("/home/lab/shop");
  await expect(confirm).not.toBeChecked();
  await expect(submit).toBeDisabled();
  expect(calls).toEqual([
    { action: "targets" },
    { action: "transfer", name: "Lab" },
  ]);
});

test("project transfer shows a refused dirty-project error without claiming success", async ({ page, open }) => {
  await page.route("**/api/workspace/handoff", (route) => {
    const body = route.request().postDataJSON();
    if (body.action === "targets") {
      return route.fulfill({
        json: { targets: [{ name: "Studio", host: "studio-box", destination: "/srv/projects/shop" }] },
      });
    }
    return route.fulfill({
      status: 409,
      json: { error: "working tree is dirty; commit or stash changes first" },
    });
  });

  await open("/connect#transfer");
  await expect(page.getByTestId("project-transfer-target")).toHaveValue("Studio");
  await page.getByTestId("project-transfer-confirm").check();
  await page.getByTestId("project-transfer-submit").click();
  await expect(page.getByTestId("project-transfer").getByRole("alert")).toContainText(
    "working tree is dirty; commit or stash changes first",
  );
  await expect(page.getByTestId("project-transfer-result")).toHaveCount(0);
});
