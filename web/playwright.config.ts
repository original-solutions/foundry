import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 180_000,
  expect: { timeout: 30_000 },
  reporter: "list",
  snapshotPathTemplate: "test-results/flow-visual/{arg}{ext}",
  updateSnapshots: "none",
  globalSetup: "./e2e/global-setup.ts",
  use: { channel: "chrome", trace: "retain-on-failure", launchOptions: { args: ["--disable-webgl"] } },
});
