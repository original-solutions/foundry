// @vitest-environment node
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";

const SOURCE = path.resolve(import.meta.dirname, "../../docs/specs/review-gate");
const GENERATED = path.resolve(import.meta.dirname, "generated/review-prompts.json");
const REGENERATE = "(cd web && FOUNDRY_BLESS=1 npx vitest run src/reviewPrompts.test.ts)";

function persona(file: string): { name: string; prompt: string } {
  const text = readFileSync(path.join(SOURCE, "personas", file), "utf8");
  const [, name, prompt] = /^# (.+)\n([\s\S]+)$/.exec(text) ?? [];
  if (!name || !prompt?.trim()) throw new Error(`${file} is not a heading and a prompt`);
  return { name: name.trim(), prompt: prompt.trim() };
}

function belowTheLine(file: string): string {
  const parts = readFileSync(path.join(SOURCE, file), "utf8").split("\n---\n");
  const prompt = parts[1]?.trim();
  if (parts.length !== 2 || !prompt) throw new Error(`${file} does not have its prompt below one line`);
  return prompt;
}

it("holds every review prompt as docs/specs/review-gate/ words it", () => {
  const files = readdirSync(path.join(SOURCE, "personas")).sort();
  const personas = Object.fromEntries(files.map((file) => [path.basename(file, ".md"), persona(file)]));
  const written = `${JSON.stringify({ personas, shared: belowTheLine("shared.md"), checker: belowTheLine("checker.md") }, null, 2)}\n`;
  if (process.env.FOUNDRY_BLESS === "1") writeFileSync(GENERATED, written);
  expect(readFileSync(GENERATED, "utf8"), `regenerate it with: ${REGENERATE}`).toBe(written);
});
