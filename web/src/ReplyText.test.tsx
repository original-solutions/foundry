import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ReplyText } from "./ReplyText";

const shown = (text: string) => render(<ReplyText text={text} />).container;
const all = (root: HTMLElement, selector: string) => Array.from(root.querySelectorAll(selector)).map((element) => element.textContent);

describe("ReplyText", () => {
  it("shows bold and code as elements, with no marker characters left", () => {
    const root = shown("Run **12** waits on `cargo nextest` and **`main`**.");
    expect(all(root, "strong")).toEqual(["12", "main"]);
    expect(all(root, "code")).toEqual(["cargo nextest", "main"]);
    expect(root.querySelector("strong code")?.textContent).toBe("main");
    expect(root.textContent).toBe("Run 12 waits on cargo nextest and main.");
  });

  it("shows a dash list and a numbered list as lists, with no markers left", () => {
    const root = shown("Waiting:\n- **#12** needs an answer\n- #14 is stuck\n\n3. first\n4. second");
    expect(all(root, "ul > li")).toEqual(["#12 needs an answer", "#14 is stuck"]);
    expect(all(root, "ol > li")).toEqual(["first", "second"]);
    expect(root.querySelector("ol")?.getAttribute("start")).toBe("3");
    expect(root.querySelector("ul li strong")?.textContent).toBe("#12");
    expect(all(root, "p")).toEqual(["Waiting:"]);
  });

  it("starts a numbered list at one without a start attribute", () => {
    const root = shown("1. one\n2. two");
    expect(root.querySelector("ol")?.hasAttribute("start")).toBe(false);
    expect(all(root, "ol > li")).toEqual(["one", "two"]);
  });

  it("nests a list indented under an item", () => {
    const root = shown("- outer\n  - inner one\n  - inner two\n- next");
    const outer = root.querySelector(":scope > div > ul");
    expect(outer?.children).toHaveLength(2);
    expect(all(root, "ul ul > li")).toEqual(["inner one", "inner two"]);
    expect(outer?.children[1].textContent).toBe("next");
  });

  it("keeps a line that follows an item without a blank line in that item", () => {
    const root = shown("- first\n  goes on\n- second");
    expect(all(root, "ul > li")).toEqual(["first\ngoes on", "second"]);
  });

  it("shows headings below the page's own, with no hashes left", () => {
    const root = shown("# Waiting\n## On you\n#### Small\nText");
    expect(all(root, "h3")).toEqual(["Waiting"]);
    expect(all(root, "h4")).toEqual(["On you"]);
    expect(all(root, "h6")).toEqual(["Small"]);
    expect(root.querySelectorAll("h1, h2")).toHaveLength(0);
    expect(all(root, "p")).toEqual(["Text"]);
  });

  it("splits paragraphs on a blank line and keeps a single line break inside one", () => {
    const root = shown("First line\nsame paragraph\n\n\nSecond paragraph");
    expect(all(root, "p")).toEqual(["First line\nsame paragraph", "Second paragraph"]);
  });

  it("shows HTML as the text it is, makes no link and loads no image", () => {
    const text = 'Look <img src=x onerror="alert(1)"> and [a](javascript:alert(1)) and ![b](https://example.com/b.png) <script>alert(2)</script> <a href="https://example.com">x</a>';
    const root = shown(text);
    expect(root.querySelectorAll("img, a, script, iframe")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it("leaves an unclosed or spaced bold, a lone backtick and other marks as typed", () => {
    const text = "Open **bold and ** spaced ** and a ` tick, *one star*, _under_, + plus, * star, \\*escaped\\*";
    const root = shown(text);
    expect(root.querySelectorAll("strong, em, code, ul, ol")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it("leaves a dash or number with no space after it as typed", () => {
    const root = shown("-not a list\n1.not a list either\n#not a heading");
    expect(root.querySelectorAll("ul, ol, h3")).toHaveLength(0);
    expect(root.textContent).toBe("-not a list\n1.not a list either\n#not a heading");
  });

  it("shows a fenced block as written, parsing nothing inside it", () => {
    const root = shown("Run:\n```\n# not a heading\n- not a list\n**not bold**\n```\nDone");
    expect(all(root, "pre")).toEqual(["```\n# not a heading\n- not a list\n**not bold**\n```"]);
    expect(root.querySelectorAll("h3, ul, strong")).toHaveLength(0);
    expect(all(root, "p")).toEqual(["Run:", "Done"]);
  });

  it("keeps a fence with no end as a block to the end of the reply", () => {
    const root = shown("```\n- one\n\n- two");
    expect(all(root, "pre")).toEqual(["```\n- one\n\n- two"]);
  });

  it("parses nothing inside code, and closes code only on the same number of backticks", () => {
    const root = shown("Use ``a `b` **c**`` then `x`");
    expect(all(root, "code")).toEqual(["a `b` **c**", "x"]);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
  });

  it("does not close bold on a marker inside code", () => {
    const root = shown("**start `a**b` end**");
    expect(all(root, "strong")).toEqual(["start a**b end"]);
    expect(all(root, "code")).toEqual(["a**b"]);
  });

  it("lets code and a fenced block break a long unbroken path", () => {
    const path = "/workspace/foundry/crates/foundryd/src/factory/vims/a-very-long-file-name-with-no-break-at-all.rs";
    const root = shown(`See \`${path}\`\n\n\`\`\`\n${path}\n\`\`\``);
    expect(root.querySelector("code")?.className).toMatch(/wrap-anywhere/);
    expect(root.querySelector("pre")?.className).toMatch(/wrap-anywhere/);
    expect(root.querySelector("pre")?.className).toMatch(/whitespace-pre-wrap/);
    expect(root.firstElementChild?.className).toMatch(/wrap-anywhere|break-words/);
    expect(root.firstElementChild?.className).toMatch(/min-w-0/);
  });

  it("closes a fence of four backticks only on a run at least as long", () => {
    const root = shown("````\n```\nx\n````\nafter **b**");
    expect(all(root, "pre")).toEqual(["````\n```\nx\n````"]);
    expect(all(root, "strong")).toEqual(["b"]);
  });

  it("does not open a fence on a line whose backticks close on it", () => {
    const root = shown("```js``` inline\nnext **b**");
    expect(root.querySelectorAll("pre")).toHaveLength(0);
    expect(all(root, "strong")).toEqual(["b"]);
  });

  it("leaves runs of stars as typed", () => {
    const text = "***** and ***bold*** and ****";
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it.each(["***bold**", "**bold***"])("leaves a bold with a third star on one side as typed: %s", (text) => {
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it("shows a long reply of unclosed bold quickly", () => {
    const text = "**a ".repeat(20000);
    const started = performance.now();
    const root = shown(text);
    expect(performance.now() - started).toBeLessThan(1000);
    expect(root.textContent).toBe(text);
  });

  it("shows nothing for an empty reply", () => {
    expect(shown("").textContent).toBe("");
  });
});
