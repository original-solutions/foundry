import { ESLint, RuleTester, type Rule } from "eslint";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import tseslint from "typescript-eslint";
import { describe, expect, it } from "vitest";
import noComments from "./no-comments.js";

RuleTester.describe = describe;
RuleTester.it = it;

const tester = new RuleTester({
  languageOptions: {
    parser: tseslint.parser,
    parserOptions: { ecmaFeatures: { jsx: true } },
  },
});

tester.run("no-comments", noComments as unknown as Rule.RuleModule, {
  valid: [
    "const url = 'http://x';",
    "// eslint-disable-next-line no-console\nconsole.log(1);",
    "/* eslint-disable */",
    "/* eslint no-console: off */",
    "/* global foo */",
    "/* globals foo, bar: true */",
    "const a = 1; // eslint-disable-line",
    "// @ts-expect-error the type is wrong\nconst a: number = 'x';",
    "// @ts-ignore\nconst a: number = 'x';",
    "// @vitest-environment node\nexport {};",
    '/// <reference types="vite/client" />',
  ],
  invalid: [
    { code: "const a = 1; // one", errors: [{ messageId: "comment" }] },
    { code: "/** The answer. */\nexport const a = 42;", errors: [{ messageId: "comment" }] },
    { code: "const a = <div>{/* x */}</div>;", errors: [{ messageId: "comment" }] },
    { code: "// global state lives here\nexport {};", errors: [{ messageId: "comment" }] },
    { code: "// eslint is noisy here\nexport {};", errors: [{ messageId: "comment" }] },
    { code: "// eslint-disable\nexport {};", errors: [{ messageId: "comment" }] },
    { code: "// @ts-whatever this is\nexport {};", errors: [{ messageId: "comment" }] },
    { code: "// @vitest-environmental note\nexport {};", errors: [{ messageId: "comment" }] },
  ],
});

const web = join(import.meta.dirname, "..");

describe("web/eslint.config.js", () => {
  it.each(["src/x.ts", "src/x.tsx", "e2e/x.ts", "x.config.ts", "eslint/x.js", "x.mjs", "x.cjs"])("bans a comment in %s", async (filePath) => {
    const [result] = await new ESLint({ cwd: web }).lintText("globalThis.a = 1; // x\n", { filePath });
    expect(result.messages.map((m) => m.ruleId)).toContain("foundry/no-comments");
  });
});
const generated = new Set(["node_modules", "dist", "playwright-report", "test-results"]);
const markup = (dir: string): string[] =>
  readdirSync(join(web, dir), { withFileTypes: true }).flatMap((e) =>
    e.isDirectory()
      ? generated.has(e.name) || e.name.startsWith(".")
        ? []
        : markup(`${dir}${e.name}/`)
      : /\.(css|html)$/.test(e.name)
        ? [`${dir}${e.name}`]
        : [],
  );

describe("web/ stylesheets and pages", () => {
  it("are all found", () => {
    expect(markup("")).toEqual(expect.arrayContaining(["index.html", "src/index.css"]));
  });

  it("carry no comments", () => {
    const commented = markup("").filter((file) => /\/\*|<!--/.test(readFileSync(join(web, file), "utf8")));
    expect(commented).toEqual([]);
  });
});
