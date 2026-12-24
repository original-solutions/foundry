import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ReplyText } from "./ReplyText";

const shown = (text: string) => render(<ReplyText text={text} />).container;
const all = (root: ParentNode, selector: string) => Array.from(root.querySelectorAll(selector)).map((element) => element.textContent);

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

  it("shows each numbered item with the number it was written with", () => {
    const root = shown("3. Always run fmt\n4. Then test\n7. Never touch the lockfile");
    const items = root.querySelectorAll("ol > li");
    expect(root.querySelector("ol")?.getAttribute("start")).toBe("3");
    expect(items[0].hasAttribute("value")).toBe(false);
    expect(items[1].hasAttribute("value")).toBe(false);
    expect(items[2].getAttribute("value")).toBe("7");
  });

  it("shows a list under a numbered item as its own list, and goes on with the written number", () => {
    const root = shown("1. Answer #12\n   - run `cargo fmt`\n2. Retry #14");
    const lists = root.querySelectorAll(":scope > div > ol, :scope > div > ul");
    expect(Array.from(lists).map((list) => list.tagName)).toEqual(["OL", "UL", "OL"]);
    expect(all(root, "ol > li")).toEqual(["Answer #12", "Retry #14"]);
    expect(all(root, "ul > li")).toEqual(["run cargo fmt"]);
    expect(lists[2].getAttribute("start")).toBe("2");
    expect(root.querySelectorAll("li ul, li ol")).toHaveLength(0);
  });

  it("goes on with the written number after a blank line between numbered items", () => {
    const root = shown("1. one\n\n2. two");
    expect(all(root, "ol > li")).toEqual(["one", "two"]);
    expect(root.querySelectorAll("ol")[1].getAttribute("start")).toBe("2");
  });


  it("ends a list at a fence straight after an item, and shows the fence as written", () => {
    const root = shown("1. Run:\n```\n# note\n**x**\n```\n2. Next");
    expect(all(root, "pre")).toEqual(["```\n# note\n**x**\n```"]);
    expect(root.querySelectorAll("strong, h3")).toHaveLength(0);
    const lists = root.querySelectorAll(":scope > div > ol");
    expect(lists).toHaveLength(2);
    expect(lists[1].getAttribute("start")).toBe("2");
    expect(all(root, "ol > li")).toEqual(["Run:", "Next"]);
  });

  it("ends a list at a heading straight after an item", () => {
    const root = shown("1. one\n## Then\n2. two");
    expect(all(root, "h4")).toEqual(["Then"]);
    const lists = root.querySelectorAll(":scope > div > ol");
    expect(lists).toHaveLength(2);
    expect(lists[1].getAttribute("start")).toBe("2");
  });

  it("shows bold and code inside a heading, and levels five and six as the smallest heading", () => {
    const root = shown("## **Waiting** on `main`\n##### Five\n###### Six");
    expect(root.querySelector("h4 strong")?.textContent).toBe("Waiting");
    expect(root.querySelector("h4 code")?.textContent).toBe("main");
    expect(all(root, "h4")).toEqual(["Waiting on main"]);
    expect(all(root, "h6")).toEqual(["Five", "Six"]);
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

  it("shows a fence with no end as written to the end of the reply", () => {
    const root = shown("```\n- one\n\n- two");
    expect(all(root, "pre")).toEqual(["```\n- one\n\n- two"]);
    expect(root.querySelectorAll("ul")).toHaveLength(0);
  });

  it("shows a fence under a list item as written, whole to the next fence line, and goes on with the list after it", () => {
    const root = shown("- Run:\n ```yaml\nsteps:\n- run: a\n\n- run: b\n ```\n- Next");
    expect(all(root, "pre")).toEqual([" ```yaml\nsteps:\n- run: a\n\n- run: b\n ```"]);
    expect(all(root, "ul > li")).toEqual(["Run:", "Next"]);
    expect(root.querySelectorAll("li pre")).toHaveLength(0);
  });

  it.each([
    ["1. a\n ```\n x\n\nDone\n\n- b\n ```sh\n y\n ```", "a", [" ```\n x\n\nDone\n\n- b\n ```sh", " ```"]],
    ["- a\n  ```\n  x\n\nDone **now**\n\n# Then\n\n```sh\ny\n```", "a", ["  ```\n  x\n\nDone **now**\n\n# Then\n\n```sh", "```"]],
    ["````\n```\nx\n````\nafter", "", ["````\n```", "````\nafter"]],
  ])("shows what follows a fence line as written up to the next fence line, losing no character when they do not pair up: %s", (reply, before, written) => {
    const root = shown(reply);
    const kept = (text: string | null) => text?.replace(/\s+/g, "");
    expect(all(root, "pre")).toEqual(written);
    expect(kept(root.textContent)).toBe(kept(before + reply.slice(reply.indexOf("`"))));
    expect(root.querySelectorAll("strong, h3, li pre")).toHaveLength(0);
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

  it("closes a bold on the nearest opener before it, leaving an unclosed one as typed", () => {
    const root = shown("**unclosed and **#12** waits");
    expect(all(root, "strong")).toEqual(["#12"]);
    expect(root.textContent).toBe("**unclosed and #12 waits");
  });

  it("leaves a bold inside a bold to the inner pair", () => {
    const root = shown("**a **b** c**");
    expect(all(root, "strong")).toEqual(["b"]);
    expect(root.textContent).toBe("**a b c**");
  });

  it.each(['Globs "**.ts", "web/**" only', "Paths (**.ts, web/**) only", 'Globs "**.ts", "**.js" only', "Changed **.ts and **.tsx files", "src/**/*.ts and test/**/*.ts", "Ignore **/node_modules/** here", "Changed crates/**, web/** only", "See crates/**; then web/**.", 'Set paths to "crates/**", "web/**" only', "Paths [crates/**] or {web/**} or docs/**?", "Branches release/**, hotfix-** only", "2**10 and 2**20", "Pass f(**opts) and then g(**kw) here"])("shows the stars of a glob, a power or a call as written: %s", (text) => {
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it.each(["Open **/director** now", "Look in **crates/foundryd/** first", "Copy **.env** first"])("shows a bold that starts at a slash or a stop, or ends at a slash, as written: %s", (text) => {
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it.each([
    ["Access is **read**/**write**", ["read", "write"], "Access is read/write"],
    ["the **12**th run", ["12"], "the 12th run"],
    ["three **PR**s open", ["PR"], "three PRs open"],
    ["**see src/**/*.ts** first", ["see src/**/*.ts"], "see src/**/*.ts first"],
    ["2**10 and 2**20 is **big**", ["big"], "2**10 and 2**20 is big"],
    ["Waiting on **#12**/**#14**/**#15**", ["#12", "#14", "#15"], "Waiting on #12/#14/#15"],
    ['Pick **"Retry"**/**"Skip"**', ['"Retry"', '"Skip"'], 'Pick "Retry"/"Skip"'],
    ["**Note** src/**.ts and test/** too", ["Note"], "Note src/**.ts and test/** too"],
    ["Modes are `read`/**`write`**", ["write"], "Modes are read/write"],
    ["Open **`/director`** and copy **`.env`**", ["/director", ".env"], "Open /director and copy .env"],
    ["**Note:** it waits (**twice**).", ["Note:", "twice"], "Note: it waits (twice)."],
  ])("bolds a pair next to a slash, a suffix or punctuation: %s", (text, strong, plain) => {
    const root = shown(text);
    expect(all(root, "strong")).toEqual(strong);
    expect(root.textContent).toBe(plain);
  });

  it.each([
    ["unclosed bold", "**a "],
    ["unclosed code", "`a ``b "],
    ["fence lines", "```\n"],
    ["list items", "- a\n"],
  ])("shows a long reply of %s quickly", (_, piece) => {
    const text = piece.repeat(20000);
    const started = performance.now();
    const root = shown(text);
    expect(performance.now() - started).toBeLessThan(2000);
    expect(root.textContent?.replace(/\s/g, "").length).toBeGreaterThan(0);
  });

  it("shows nothing for an empty reply", () => {
    expect(shown("").textContent).toBe("");
  });
});
