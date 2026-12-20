import { defineConfig } from "@playwright/test";
import main from "./playwright.config";

process.env.FOUNDRY_E2E_FRESH = "1";

export default defineConfig({
  ...main,
  outputDir: "test-results/first-run",
  projects: [{ name: "first-run", testMatch: "first-run.spec.ts" }],
});
