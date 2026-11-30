import { RuleTester, type Rule } from "eslint";
import tseslint from "typescript-eslint";
import { describe, it } from "vitest";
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
    "// @ts-expect-error the type is wrong\nconst a: number = 'x';",
    "// @vitest-environment node\nexport {};",
    '/// <reference types="vite/client" />',
  ],
  invalid: [
    { code: "const a = 1; // one", errors: [{ messageId: "comment" }] },
    { code: "/** The answer. */\nexport const a = 42;", errors: [{ messageId: "comment" }] },
    { code: "const a = <div>{/* x */}</div>;", errors: [{ messageId: "comment" }] },
  ],
});
