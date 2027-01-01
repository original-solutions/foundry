import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 180_000,
  expect: { timeout: 30_000 },
  reporter: "list",
  updateSnapshots: "none",
  globalSetup: "./e2e/global-setup.ts",
  use: { channel: "chrome", colorScheme: "dark", trace: "retain-on-failure", launchOptions: { args: ["--disable-webgl"] } },
  projects: [
    { name: "flow-visual", testMatch: "flow-visual.spec.ts", snapshotPathTemplate: "test-results/flow-visual/{arg}{ext}" },
    { name: "accounts-visual", testMatch: "accounts-visual.spec.ts", snapshotPathTemplate: "test-results/accounts-visual/{arg}{ext}" },
    { name: "plugins-visual", testMatch: "plugins-visual.spec.ts", snapshotPathTemplate: "test-results/plugins-visual/{arg}{ext}" },
    { name: "workflow-visual", testMatch: "workflow-visual.spec.ts", snapshotPathTemplate: "test-results/workflow-visual/{arg}{ext}" },
    { name: "council-visual", testMatch: "council-visual.spec.ts", snapshotPathTemplate: "test-results/council-visual/{arg}{ext}" },
    { name: "e2e", testIgnore: ["flow-visual.spec.ts", "accounts-visual.spec.ts", "plugins-visual.spec.ts", "workflow-visual.spec.ts", "council-visual.spec.ts", "first-run.spec.ts"] },
  ],
});
