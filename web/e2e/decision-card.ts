import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page } from "@playwright/test";

export interface Choice {
  kind: "settle" | "fix";
  text: string;
  needs_text: boolean;
}

interface Question {
  id: string;
  question: string;
  site: string;
  title: string;
  reasoning: string;
  objection: string;
  choices: Choice[];
}

interface Told {
  issue: number;
  issue_url: string;
  pr: number;
  pr_url: string;
  questions: Question[];
  decided: { id: string; reason: string }[];
  report: string;
}

export interface Case {
  issue: number;
  run: string;
  title: string;
  director: string;
  finding: string;
  told: Told;
}

export const { cases } = JSON.parse(readFileSync(path.join(import.meta.dirname, "../src/recorded_decision_cases.json"), "utf8")) as { cases: Case[] };

export const INSTRUCTION = "Widen the change.";

export const PLACES = ["card", "peek", "one by one"] as const;

export async function openAt(page: Page, place: (typeof PLACES)[number], { title }: Case): Promise<Locator> {
  const card = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: title, exact: true });
  await expect(card).toBeVisible();
  if (place === "card") return card.getByRole("region", { name: "The Director asks" });
  if (place === "peek") {
    await card.getByRole("heading", { name: title }).click();
    return page.getByRole("complementary", { name: `Peek at ${title}` }).getByRole("region", { name: "The Director asks" });
  }
  await page.getByRole("button", { name: /one by one/ }).click();
  await page.getByRole("list", { name: "What needs you" }).getByRole("button", { name: title }).click();
  await expect(page.getByRole("heading", { name: title, level: 3 })).toBeVisible();
  return page.getByRole("region", { name: "The Director asks" });
}

export async function showsAll(asks: Locator, { told }: Case) {
  const [question] = told.questions;
  const [opening] = told.report.split("\n");
  for (const text of [question.question, question.site, question.title, question.reasoning, question.objection, ...told.decided.map(({ reason }) => reason)]) await expect(asks).toContainText(text);
  await expect(asks.getByRole("link", { name: `Pull request #${told.pr}` })).toHaveAttribute("href", told.pr_url);
  await expect(asks.getByRole("link", { name: `issue #${told.issue}` })).toHaveAttribute("href", told.issue_url);
  await expect(asks).toContainText("Answering does not edit the issue");
  await expect(asks).not.toContainText(opening);
  await asks.getByRole("button", { name: "Show the session's report" }).click();
  await expect(asks).toContainText(opening);
  await asks.getByRole("button", { name: "Hide the session's report" }).click();
  await expect(asks).not.toContainText(opening);
  await expect(asks.page().getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);
}
