import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { RunMessage } from "./RunMessage";

afterEach(cleanup);

const STUCK =
  "the session stopped and said it was stuck\n\nI didn't change anything.\n\n**What failed:** Growth checks flags two rows:\n- `bills -> conflicts`: `bills/staff/bill-review-parts.tsx:10`\n- `bills -> people`: `bills/staff/bill-people.tsx:4`";

function draw(text: string, kind: "stuck" | "needs_info" = "stuck", clamp = false) {
  const { container } = render(<RunMessage kind={kind} text={text} clamp={clamp} />);
  const box = container.querySelector("[data-run-message]") as HTMLElement;
  return { box, head: box.firstElementChild as HTMLElement, body: box.querySelector("[data-run-text]") as HTMLElement };
}

const classes = (e: Element) => e.className.split(" ");

describe("RunMessage", () => {
  it("draws a stuck run's reason in a box like the Director's, headed RUN · STUCK in err with no icon", () => {
    const { box, head } = draw("gate red three times");
    expect(box.getAttribute("data-run-message")).toBe("stuck");
    expect(classes(box)).toEqual(expect.arrayContaining(["flex", "flex-col", "gap-1", "rounded-md", "bg-(--flow-raised)", "px-2.5", "py-2"]));
    expect(box.children).toHaveLength(2);
    expect(head.textContent).toBe("RUN · STUCK");
    expect(classes(head)).toEqual(expect.arrayContaining(["font-flow-mono", "text-[10px]", "leading-[normal]", "font-semibold", "tracking-[0.12em]", "text-(--flow-err)"]));
    expect(box.querySelector("svg")).toBeNull();
  });

  it("heads a needs-info run's reason RUN · NEEDS INFO in warn", () => {
    const { box, head } = draw("which login page?", "needs_info");
    expect(box.getAttribute("data-run-message")).toBe("needs_info");
    expect(head.textContent).toBe("RUN · NEEDS INFO");
    expect(classes(head)).toContain("text-(--flow-warn)");
    expect(classes(head)).not.toContain("text-(--flow-err)");
  });

  it("uses DirectorBlock's box classes, with a 1 px negative margin so its border takes no more room than the frames' outline", () => {
    const { box } = draw("gate red three times");
    expect(classes(box)).toEqual(expect.arrayContaining(["rounded-md", "border", "border-(--flow-border)", "bg-(--flow-raised)", "px-2.5", "py-2", "flex", "flex-col", "gap-1", "-m-px"]));
    expect(box.className).not.toMatch(/outline/);
  });

  it("writes the reason in flow-text at 12/17, not in the tone colour, with its first letter capitalised", () => {
    const { body } = draw("gate red three times");
    expect(classes(body)).toEqual(expect.arrayContaining(["text-xs", "leading-[17px]", "text-(--flow-text)", "break-words"]));
    expect(body.className).not.toMatch(/flow-err|flow-warn/);
    expect(body.textContent).toBe("Gate red three times");
  });

  it("breaks paragraphs on blank lines", () => {
    const { body } = draw(STUCK);
    const paragraphs = [...body.querySelectorAll("p")].map((p) => p.textContent);
    expect(paragraphs).toEqual(["The session stopped and said it was stuck", "I didn't change anything.", "What failed: Growth checks flags two rows:"]);
  });

  it("renders **bold** as strong", () => {
    const { body } = draw(STUCK);
    const strong = [...body.querySelectorAll("strong")].map((s) => s.textContent);
    expect(strong).toEqual(["What failed:"]);
    expect(body.textContent).not.toContain("**");
  });

  it("renders `code` in the mono face at 11 px", () => {
    const { body } = draw(STUCK);
    const code = [...body.querySelectorAll("code")];
    expect(code.map((c) => c.textContent)).toEqual(["bills -> conflicts", "bills/staff/bill-review-parts.tsx:10", "bills -> people", "bills/staff/bill-people.tsx:4"]);
    for (const c of code) expect(classes(c)).toEqual(expect.arrayContaining(["font-flow-mono", "text-[11px]"]));
    expect(body.textContent).not.toContain("`");
  });

  it("renders lines that start with a dash as list items", () => {
    const { body } = draw(STUCK);
    const list = body.querySelector("ul") as HTMLElement;
    const items = [...list.querySelectorAll("li")].map((li) => li.textContent);
    expect(items).toEqual(["bills -> conflicts: bills/staff/bill-review-parts.tsx:10", "bills -> people: bills/staff/bill-people.tsx:4"]);
    expect(body.querySelector("ol")).toBeNull();
  });

  it("renders lines that start with a number and a dot as numbered list items", () => {
    const { body } = draw("Two things:\n1. run the gate\n2. read **the** log");
    const list = body.querySelector("ol") as HTMLElement;
    expect([...list.querySelectorAll("li")].map((li) => li.textContent)).toEqual(["run the gate", "read the log"]);
    expect(list.querySelector("strong")?.textContent).toBe("the");
    expect(body.querySelector("ul")).toBeNull();
    expect(body.querySelector("p")?.textContent).toBe("Two things:");
  });

  it.each([
    ["a blank line", "1. Lower the bills?\n\n2. Is the Late tab in scope?"],
    ["a dash sub-list", "1. Lower the bills?\n- the seeded ones\n2. Is the Late tab in scope?"],
    ["a line of its own text", "1. Lower the bills?\nThey exceed the funding.\n2. Is the Late tab in scope?"],
  ])("keeps each item's own number when %s splits a numbered list", (_, text) => {
    const { body } = draw(text);
    const lists = [...body.querySelectorAll("ol")];
    expect(lists.map((list) => [list.start, list.textContent])).toEqual([
      [1, "Lower the bills?"],
      [2, "Is the Late tab in scope?"],
    ]);
  });

  it("links a URL as the peek's Linked does, in plain text and in bold", () => {
    const { body } = draw("see https://github.com/o/r/pull/9 and **https://github.com/o/r/issues/4**");
    const links = [...body.querySelectorAll("a")];
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["https://github.com/o/r/pull/9", "https://github.com/o/r/issues/4"]);
    for (const a of links) {
      expect(a.getAttribute("target")).toBe("_blank");
      expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    }
    expect(links[0].textContent).toBe("https://github.com/o/r/pull/9");
    expect(links[1].closest("strong")).not.toBeNull();
    expect(body.textContent).toBe("See https://github.com/o/r/pull/9 and https://github.com/o/r/issues/4");
  });

  it("does not link a URL inside code", () => {
    const { body } = draw("ran `curl https://example.com/x`");
    expect(body.querySelector("a")).toBeNull();
    expect(body.querySelector("code")?.textContent).toBe("curl https://example.com/x");
  });

  it("keeps HTML in the reason as literal text", () => {
    const said = "stuck on <img src=x onerror=alert(1)> and <b>this</b>";
    const { body } = draw(said);
    expect(body.querySelector("img")).toBeNull();
    expect(body.querySelector("b")).toBeNull();
    expect(body.textContent).toBe("Stuck on <img src=x onerror=alert(1)> and <b>this</b>");
  });

  it("leaves an unclosed ** or ` as it is", () => {
    const { body } = draw("a **half and a `tick");
    expect(body.querySelector("strong")).toBeNull();
    expect(body.querySelector("code")).toBeNull();
    expect(body.textContent).toBe("A **half and a `tick");
  });

  it("does not make code of two backticks on different lines", () => {
    const { body } = draw("run `npm\nci` again");
    expect(body.querySelector("code")).toBeNull();
    expect(body.textContent).toBe("Run `npm\nci` again");
  });

  it("keeps a single line break inside a paragraph", () => {
    const { body } = draw("first line\nsecond line");
    const paragraphs = [...body.querySelectorAll("p")];
    expect(paragraphs).toHaveLength(1);
    expect(paragraphs[0].textContent).toBe("First line\nsecond line");
    expect(classes(paragraphs[0])).toContain("whitespace-pre-line");
  });

  it("cuts the text at 6 lines when it clamps, and the head does not count", () => {
    const { head, body } = draw(STUCK, "stuck", true);
    expect(classes(body)).toContain("line-clamp-6");
    expect(head.className).not.toMatch(/line-clamp/);
  });

  it("shows the whole text when it does not clamp", () => {
    const { body } = draw(STUCK);
    expect(body.className).not.toMatch(/line-clamp|truncate/);
  });

  it("runs a tight reason on as one text, with each list item's own mark and number", () => {
    const { container } = render(<RunMessage kind="stuck" text={"two\nrows:\n- **a**\n- `b`\n\n3. c\n4. d"} clamp tight />);
    const text = container.querySelector("[data-run-text]") as HTMLElement;
    expect(text.textContent?.replace(/\s+/g, " ").trim()).toBe("Two rows: - a - b 3. c 4. d");
    expect([...text.querySelectorAll("p, ul, ol, li")].every((e) => classes(e).includes("inline") && !classes(e).includes("whitespace-pre-line"))).toBe(true);
    expect(text.querySelector("strong")?.textContent).toBe("a");
    expect(text.querySelector("code")?.textContent).toBe("b");
  });
});
