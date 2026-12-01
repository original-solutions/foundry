import js from "@eslint/js";
import reactHooks from "eslint-plugin-react-hooks";
import { defineConfig, globalIgnores } from "eslint/config";
import globals from "globals";
import tseslint from "typescript-eslint";
import noComments from "./eslint/no-comments.js";

const foundry = { rules: { "no-comments": noComments } };

export default defineConfig([
  globalIgnores(["dist"]),
  {
    files: ["**/*.{ts,tsx}"],
    extends: [js.configs.recommended, tseslint.configs.recommended, reactHooks.configs.flat.recommended],
    plugins: { foundry },
    rules: { "foundry/no-comments": "error", "no-empty": ["error", { allowEmptyCatch: true }] },
    languageOptions: {
      globals: globals.browser,
    },
  },
  {
    files: ["**/*.{js,mjs,cjs}"],
    plugins: { foundry },
    rules: { "foundry/no-comments": "error" },
  },
  {
    files: ["e2e/**", "*.config.ts", "guide.test.ts"],
    languageOptions: { globals: globals.node },
  },
]);
