import { render } from "@testing-library/react";
import { renderToStaticMarkup } from "react-dom/server";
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

  it.each(["####### Seven", " # Indented", "* star", "1) paren"])("leaves %j as typed, outside the block rules", (text) => {
    const root = shown(text);
    expect(root.querySelectorAll("h3, h4, h5, h6, ul, ol")).toHaveLength(0);
    expect(all(root, "p")).toEqual([text]);
  });

  it("shows an indented dash item as one more item of the same list", () => {
    const root = shown("- outer\n  - inner one\n  - inner two\n- next");
    expect(root.querySelectorAll("ul")).toHaveLength(1);
    expect(all(root, "ul > li")).toEqual(["outer", "inner one", "inner two", "next"]);
  });

  it.each([
    ["Steps:\n1. one\n2. two", "Steps:", null, ["one", "two"]],
    ["Last good run was\n14. It passed.", "Last good run was", "14", ["It passed."]],
  ])("starts a numbered list straight after a paragraph line, at any number: %j", (text, before, start, items) => {
    const root = shown(text);
    expect(all(root, "p")).toEqual([before]);
    expect(root.querySelector("ol")?.getAttribute("start")).toBe(start);
    expect(all(root, "ol > li")).toEqual(items);
  });

  it("shows a two-digit number as the number of its item", () => {
    const root = shown("12. twelfth");
    expect(root.querySelector("ol")?.getAttribute("start")).toBe("12");
    expect(all(root, "ol > li")).toEqual(["twelfth"]);
  });

  it.each(["'", '"', "\u201c", "\u201d", "\u2018", "\u2019"])("opens bold straight after the quote %j", (quote) => {
    const root = shown(`${quote}**b** c`);
    expect(all(root, "strong")).toEqual(["b"]);
    expect(root.textContent).toBe(`${quote}b c`);
  });

  it("does not open another bold on a marker that closed one", () => {
    const root = shown('**"a"**, b**');
    expect(all(root, "strong")).toEqual(['"a"']);
    expect(root.textContent).toBe('"a", b**');
  });

  it("shows a fenced block as written, parsing nothing inside it", () => {
    const root = shown("Run:\n```\n# not a heading\n- not a list\n**not bold**\n```\nDone");
    expect(all(root, "pre")).toEqual(["```\n# not a heading\n- not a list\n**not bold**\n```"]);
    expect(root.querySelectorAll("h3, ul, strong")).toHaveLength(0);
    expect(all(root, "p")).toEqual(["Run:", "Done"]);
  });

  it("shows a fence opener with no closing line as typed, and reads the lines after it", () => {
    const root = shown("```\n- one\n\n- two **b**");
    expect(root.querySelectorAll("pre")).toHaveLength(0);
    expect(all(root, "p")).toEqual(["```"]);
    expect(all(root, "ul > li")).toEqual(["one", "two b"]);
  });

  it("shows a fence under a list item as its own block, whole to its closing line, and starts a new list after it", () => {
    const root = shown("- Run:\n ```yaml\nsteps:\n- run: a\n\n- run: b\n ```\n- Next");
    expect(all(root, "pre")).toEqual([" ```yaml\nsteps:\n- run: a\n\n- run: b\n ```"]);
    expect(root.querySelectorAll(":scope > div > ul")).toHaveLength(2);
    expect(all(root, "ul > li")).toEqual(["Run:", "Next"]);
    expect(root.querySelectorAll("li pre")).toHaveLength(0);
  });

  it("runs a fence to the next line that is exactly three backticks, whatever is between them", () => {
    const root = shown("1. a\n ```\n x\n\nDone **now**\n\n- b\n ```sh\n y\n````\n ```\nafter");
    expect(all(root, "pre")).toEqual([" ```\n x\n\nDone **now**\n\n- b\n ```sh\n y\n````\n ```"]);
    expect(all(root, "ol > li")).toEqual(["a"]);
    expect(all(root, "p")).toEqual(["after"]);
    expect(root.querySelectorAll("ul, strong")).toHaveLength(0);
  });

  it("closes a fence opened with four backticks at the first line of exactly three", () => {
    const root = shown("````\n```\nx\n````\nafter");
    expect(all(root, "pre")).toEqual(["````\n```"]);
    expect(all(root, "p")).toEqual(["x\n````\nafter"]);
  });

  it("opens a fence on a line that has more backticks after its first three", () => {
    const root = shown("```npm ci``` installs it.\n\nThen **wait**.\n\n```sh\nnpm test\n```\nafter");
    expect(all(root, "pre")).toEqual(["```npm ci``` installs it.\n\nThen **wait**.\n\n```sh\nnpm test\n```"]);
    expect(all(root, "p")).toEqual(["after"]);
  });

  it("reads three backticks after an item's marker as the item's text, and the next fence line as an opener", () => {
    const root = shown("- ```sh\n npm ci\n ```\n\nDone\n```\nafter");
    expect(all(root, "ul > li")).toEqual(["```sh\nnpm ci"]);
    expect(all(root, "pre")).toEqual([" ```\n\nDone\n```"]);
    expect(all(root, "p")).toEqual(["after"]);
  });

  it("opens the next fence after a closing line", () => {
    const root = shown("```\na\n```\n```\nb\n```");
    expect(all(root, "pre")).toEqual(["```\na\n```", "```\nb\n```"]);
  });

  it("shows a line of backticks that close on it as typed when no closing line follows", () => {
    const root = shown("```js``` inline\nnext **b**");
    expect(root.querySelectorAll("pre")).toHaveLength(0);
    expect(all(root, "code")).toEqual(["js"]);
    expect(all(root, "strong")).toEqual(["b"]);
    expect(root.textContent).toBe("``js`` inline\nnext b");
  });

  it("reads code from a backtick to the next backtick on its line, and nothing inside it", () => {
    const root = shown("Run `a **b** c` then `x` and a lone ` tick\nand an empty `` pair, `open\nclose` too");
    expect(all(root, "code")).toEqual(["a **b** c", "x"]);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe("Run a **b** c then x and a lone ` tick\nand an empty `` pair, `open\nclose` too");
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

  it("leaves runs of stars as typed", () => {
    const text = "***** and ***bold*** and **** and ***bold**";
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it.each([
    ["**/director:** shows", ["/director:"], "/director: shows"],
    ["**/director (new)** is live", ["/director (new)"], "/director (new) is live"],
    ["(**.env**)", [".env"], "(.env)"],
    ["**#12**: waits", ["#12"], "#12: waits"],
    ["**unclosed and **#12** waits", ["#12"], "**unclosed and #12 waits"],
    ["**a**/**b**", ["a"], "a/**b**"],
    ["**bold***", ["bold"], "bold*"],
    ["**a **b** c**", ["b"], "**a b c**"],
    ['Say "**yes**" or [**no**].', ["yes", "no"], 'Say "yes" or [no].'],
    ["**Note:** it waits (**twice**).", ["Note:", "twice"], "Note: it waits (twice)."],
    ["Open **/director** now", ["/director"], "Open /director now"],
    ["Copy **.env** first", [".env"], "Copy .env first"],
    ["2**10 and 2**20 is **big**", ["big"], "2**10 and 2**20 is big"],
    ["Open **`/director`** and copy **`.env`**", ["/director", ".env"], "Open /director and copy .env"],
    ["- **#12** needs **you**", ["#12", "you"], "#12 needs you"],
  ])("bolds by the opening and closing rule: %s", (text, strong, plain) => {
    const root = shown(text);
    expect(all(root, "strong")).toEqual(strong);
    expect(root.textContent).toBe(plain);
  });

  it.each(["src/**/*.ts and test/**/*.ts", "**/*.ts and **/*.js", "**a**b", "the **12**th run", "read/**write** access", "2**10 and 2**20", "Pass f(**opts) and then g(**kw) here", "Changed crates/**, web/** only", "Open ** spaced ** now", "**over two\nlines**"])("shows stars the rule does not open or close as typed: %s", (text) => {
    const root = shown(text);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(root.textContent).toBe(text);
  });

  it.each([
    ["unclosed bold", "**a "],
    ["bold and code on one line", "`a` **b** "],
    ["lone backticks", "`a\n"],
    ["fence openers with no closing line", "```sh\n"],
    ["fences", "```\n"],
    ["list items", "- a\n"],
  ])("shows a long reply of %s quickly", (_, piece) => {
    const text = piece.repeat(20000);
    const started = performance.now();
    const markup = renderToStaticMarkup(<ReplyText text={text} />);
    expect(performance.now() - started).toBeLessThan(2000);
    expect(markup.length).toBeGreaterThan(20000);
  });

  it("shows nothing for an empty reply", () => {
    expect(shown("").textContent).toBe("");
  });
});
