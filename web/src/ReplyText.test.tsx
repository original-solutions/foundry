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

  it("shows a fence under a nested item as a block of that item, as written", () => {
    const root = shown("- a\n  - b\n    ```yaml\n    steps:\n    - run: x\n    ```\n- c");
    expect(all(root, "ul ul > li > pre")).toEqual(["```yaml\nsteps:\n- run: x\n```"]);
    expect(all(root, "ul ul > li")).toHaveLength(1);
    expect(root.querySelectorAll("ul ul ul")).toHaveLength(0);
    expect(root.querySelector(":scope > div > ul")?.children).toHaveLength(2);
  });

  it("ends a list at a line on the margin after an item's fence", () => {
    const root = shown("- a\n  ```\n  x\n  ```\nafter\n\n- b\n  ```\n  y\n  ```\n  more of b");
    expect(all(root, ":scope > div > p")).toEqual(["after"]);
    expect(all(root, "ul > li > pre")).toEqual(["```\nx\n```", "```\ny\n```"]);
    expect(all(root, "ul > li")).toEqual(["a```\nx\n```", "b```\ny\n```more of b"]);
  });

  it("shows a fence under a two-digit item as a block of that item", () => {
    const root = shown("10. Deploy:\n    ```\n    **x**\n    ```\n11. Check");
    expect(all(root, "ol > li > pre")).toEqual(["```\n**x**\n```"]);
    expect(root.querySelectorAll("strong")).toHaveLength(0);
    expect(all(root, "ol > li")).toHaveLength(2);
  });

  it("shows a fence after a blank line under a nested item as a block of that item", () => {
    const root = shown("- a\n  - b\n\n    ```yaml\n    steps:\n    - run: x\n    ```\n- c");
    expect(all(root, "ul ul > li > pre")).toEqual(["```yaml\nsteps:\n- run: x\n```"]);
    expect(root.querySelectorAll("ul ul ul, p")).toHaveLength(0);
    expect(root.querySelector(":scope > div > ul")?.children).toHaveLength(2);
  });

  it("shows a fence after a blank line under a two-digit item as a block of that item", () => {
    const root = shown("10. Deploy:\n\n    ```\n    **x**\n    ```\n11. Check");
    expect(all(root, "ol > li > pre")).toEqual(["```\n**x**\n```"]);
    expect(root.querySelectorAll("strong, p")).toHaveLength(0);
    expect(all(root, ":scope > div > ol > li")).toHaveLength(2);
  });

  it("keeps a blank line and a dash line inside an item's fence in that one block", () => {
    const root = shown("- a\n  ```\n  x\n\n  - y\n  ```\n- b");
    expect(all(root, "pre")).toEqual(["```\nx\n\n- y\n```"]);
    expect(root.querySelectorAll("ul ul")).toHaveLength(0);
    expect(all(root, ":scope > div > ul > li")).toEqual(["a```\nx\n\n- y\n```", "b"]);
  });

  it("ends an item's unclosed fence at a line indented less than it, keeping the rest outside", () => {
    const root = shown("- a\n  ```\n  x\n- b\n\nDone");
    expect(all(root, "pre")).toEqual(["```\nx"]);
    expect(all(root, ":scope > div > ul > li")).toEqual(["a```\nx", "b"]);
    expect(all(root, ":scope > div > p")).toEqual(["Done"]);
  });

  it("ends an item's unclosed fence before a paragraph and a heading on the margin after a blank line", () => {
    const root = shown("- a\n  ```\n  x\n\nDone\n\n## Next");
    expect(all(root, "pre")).toEqual(["```\nx"]);
    expect(all(root, ":scope > div > p")).toEqual(["Done"]);
    expect(all(root, "h4")).toEqual(["Next"]);
  });

  it.each(["```", "```sh"])("ends an item's unclosed fence at the next item, and shows a later fence on the margin as its own block: %s", (opener) => {
    const root = shown(`- a\n  \`\`\`\n  x\n- b\n\nDone\n\n${opener}\ncode\n\`\`\``);
    expect(all(root, "pre")).toEqual(["```\nx", `${opener}\ncode\n\`\`\``]);
    expect(all(root, ":scope > div > ul > li")).toEqual(["a```\nx", "b"]);
    expect(all(root, ":scope > div > p")).toEqual(["Done"]);
  });

  it("ends an unclosed fence on an item's own line before a later fence on the margin", () => {
    const root = shown("- ```sh\n  x\n\nDone\n\n```\ncode\n```");
    expect(all(root, "pre")).toEqual(["```sh\nx", "```\ncode\n```"]);
    expect(all(root, ":scope > div > ul > li")).toEqual(["```sh\nx"]);
    expect(all(root, ":scope > div > p")).toEqual(["Done"]);
  });

  it("keeps a three-backtick fence inside an item's four-backtick fence as code", () => {
    const root = shown("- a\n  ````\n  ```\n  x\n  ```\n  ````\n- b");
    expect(all(root, "pre")).toEqual(["````\n```\nx\n```\n````"]);
    expect(all(root, ":scope > div > ul > li")).toEqual(["a````\n```\nx\n```\n````", "b"]);
  });

  describe("an item's fence and the list's margin", () => {
    it.each(["```", "```sh"])("ends an item's unclosed fence at the next item that has its own fence: %s", (opener) => {
      const root = shown(`- a\n  ${opener}\n  x\n- b\n  ${opener}\n  y\n  \`\`\``);
      expect(all(root, ":scope > div > ul > li")).toHaveLength(2);
      expect(all(root, "pre")).toEqual([`${opener}\nx`, `${opener}\ny\n\`\`\``]);
      expect(all(root, ":scope > div > ul > li:first-child > pre")).toEqual([`${opener}\nx`]);
      expect(all(root, ":scope > div > ul > li:last-child > pre")).toEqual([`${opener}\ny\n\`\`\``]);
    });

    it("ends an item's unclosed fence at the next item even when that item's fence comes after its text", () => {
      const root = shown("- a\n  ```\n  x\n- b\n  more\n  ```\n  y");
      expect(all(root, "pre")).toEqual(["```\nx", "```\ny"]);
      expect(all(root, ":scope > div > ul > li")).toHaveLength(2);
    });

    it("ends an item's unclosed fence at a sibling item indented by one more space", () => {
      const root = shown("- a\n  ```\n  x\n - b\n   ```\n   y\n   ```");
      expect(all(root, "pre")).toEqual(["```\nx", "```\ny\n```"]);
      expect(all(root, ":scope > div > ul > li")).toHaveLength(2);
    });

    it("ends a nested item's unclosed fence at the outer list's next item of another kind", () => {
      const root = shown("1. a\n   - b\n     ```\n     x\n2. c\n     ```");
      expect(all(root, "pre")).toEqual(["```\nx", "```"]);
      expect(all(root, ":scope > div > ol > li")).toHaveLength(2);
    });

    it("ends an item's unclosed fence at a fence that opens on the margin", () => {
      const root = shown("- a\n  ```\n  x\n```sh\ny\n  ```");
      expect(all(root, "pre")).toEqual(["```\nx", "```sh\ny\n  ```"]);
      expect(all(root, ":scope > div > ul > li")).toEqual(["a```\nx"]);
    });

    it("keeps a blank line and a less indented line in an item's indented fence up to its indented closer", () => {
      const root = shown("- a\n   ```\n   x\n\n  y\n   ```\n- b");
      expect(all(root, "pre")).toEqual(["```\nx\n\ny\n```"]);
      expect(all(root, ":scope > div > ul > li")).toHaveLength(2);
    });

    it("ends the next item's fence at its own closer when that item opens it on its own line", () => {
      const root = shown("- a\n  ```\n  x\n- ```sh\n  y\n  ```\n- c");
      expect(all(root, "pre")).toEqual(["```\nx", "```sh\ny\n```"]);
      expect(all(root, ":scope > div > ul > li")).toEqual(["a```\nx", "```sh\ny\n```", "c"]);
    });

    it("closes a fence on an item's own line at a closer on the margin", () => {
      const root = shown("- ```sh\nnpm ci\n```\n\nDone");
      expect(all(root, "pre")).toEqual(["```sh\nnpm ci\n```"]);
      expect(all(root, ":scope > div > ul > li")).toHaveLength(1);
      expect(all(root, ":scope > div > p")).toEqual(["Done"]);
    });

    it("closes an item's indented fence at a closer on the margin and keeps the next item", () => {
      const root = shown("1. Run:\n   ```\nnpm ci\n```\n2. Next");
      expect(all(root, "pre")).toEqual(["```\nnpm ci\n```"]);
      expect(all(root, "ol > li")).toEqual(["Run:```\nnpm ci\n```", "Next"]);
    });

    it.each([
      ["1. Run:\n ```sh\n npm ci\n\n npm test\n```\n2. Next", "```sh\nnpm ci\n\nnpm test\n```", "ol > li", ["Run:```sh\nnpm ci\n\nnpm test\n```", "Next"]],
      ["- ```sh\nnpm ci\n\nnpm test\n```\n\nDone", "```sh\nnpm ci\n\nnpm test\n```", ":scope > div > p", ["Done"]],
      ["- a\n  ```\n      deep\n\n  shallow\n```\n- b", "```\n    deep\n\nshallow\n```", ":scope > div > ul > li", ["a```\n    deep\n\nshallow\n```", "b"]],
      ["- a\n  ```\n  x\nz\n\n  y\n```\n- b", "```\nx\nz\n\ny\n```", ":scope > div > ul > li", ["a```\nx\nz\n\ny\n```", "b"]],
    ])("closes an item's fence with a blank line in its code at a closer on the margin: %s", (reply, fence, selector, after) => {
      const root = shown(reply);
      expect(all(root, "pre")).toEqual([fence]);
      expect(all(root, selector)).toEqual(after);
    });

    it("ends an item's unclosed fence at a paragraph on the margin after a blank line, and opens the next fence there", () => {
      const root = shown("- a\n  ```\n  x\n\nText\n```\ny\n```");
      expect(all(root, "pre")).toEqual(["```\nx", "```\ny\n```"]);
      expect(all(root, ":scope > div > p")).toEqual(["Text"]);
    });

    it.each(["- Run:\n  ```yaml\nsteps:\n- run: x\n  ```\n- Next", "- Run:\n ```yaml\nsteps:\n- run: x\n ```\n- Next"])("keeps an item's fence whole up to its indented closer when an unindented code line starts with a dash in a dash list: %s", (reply) => {
      const root = shown(reply);
      expect(all(root, "pre")).toEqual(["```yaml\nsteps:\n- run: x\n```"]);
      expect(root.querySelectorAll("ul ul, p")).toHaveLength(0);
      expect(all(root, ":scope > div > ul > li")).toEqual(["Run:```yaml\nsteps:\n- run: x\n```", "Next"]);
    });

    it("still ends an item's fence at the next item when the code before it is indented and an unindented line comes after it", () => {
      const root = shown("- a\n  ```\n  x\n- b\nz\n  ```\n- c");
      expect(all(root, "pre")[0]).toBe("```\nx");
      expect(all(root, ":scope > div > ul > li")[0]).toBe("a```\nx");
    });

    it("ends an item's fence at an unindented code line in a dash list when its closer is on the margin", () => {
      const root = shown("- Run:\n  ```yaml\nsteps:\n- run: x\n```\n- Next");
      expect(all(root, "pre")[0]).toBe("```yaml");
    });

    it("ends an item's fence with an unindented code line at a fence that opens on the margin before its indented closer", () => {
      const root = shown("- a\n  ```\nz\n- b\n```sh\ny\n  ```");
      expect(all(root, "pre")[0]).toBe("```");
    });

    it("ends an item's fence with an unindented code line at the outer list's next item", () => {
      const root = shown("1. a\n   - b\n     ```\nz\n2. c\n     ```");
      expect(all(root, "pre")[0]).toBe("```");
    });

    describe("an unclosed item fence before a paragraph", () => {
      it.each(["- a\n  ```\n  x\n\nDone\n\n- b\n  ```sh\n  y\n  ```", "- a\n ```\n x\n\nDone\n\n- b\n ```sh\n y\n ```"])("ends an item's unclosed fence before a later paragraph and keeps the next list's fence: %s", (reply) => {
        const root = shown(reply);
        expect(all(root, "pre")).toEqual(["```\nx", "```sh\ny\n```"]);
        expect(all(root, ":scope > div > p")).toEqual(["Done"]);
        expect(root.querySelectorAll(":scope > div > ul")).toHaveLength(2);
      });

      it("keeps an item's fence with an unindented code line whole when every line after its blank lines stays indented", () => {
        const root = shown("- Run:\n  ```yaml\nsteps:\n- run: x\n\n  more: y\n\n  end: z\n  ```\n- Next");
        expect(all(root, "pre")).toEqual(["```yaml\nsteps:\n- run: x\n\nmore: y\n\nend: z\n```"]);
        expect(all(root, ":scope > div > ul > li")[1]).toBe("Next");
      });

      it("ends an item's fence with an unindented code line before a later paragraph and keeps the next list's fence", () => {
        const root = shown("- a\n  ```\nz\n\nDone\n\n- b\n  ```sh\n  y\n  ```");
        expect(all(root, "pre")).toEqual(["```", "```sh\ny\n```"]);
      });
    });

    it("ends a nested item's unclosed fence at the outer list's next item, and keeps that item's own fence", () => {
      const root = shown("- a\n  - b\n    ```\n    x\n- c\n  ```\n  y\n  ```\n- d");
      const outer = root.querySelectorAll(":scope > div > ul > li");
      expect(outer).toHaveLength(3);
      expect(all(root, ":scope > div > ul > li > ul > li > pre")).toEqual(["```\nx"]);
      expect(all(root, ":scope > div > ul > li:nth-child(2) > pre")).toEqual(["```\ny\n```"]);
      expect(outer[0].firstChild?.textContent).toBe("a");
      expect(outer[1].firstChild?.textContent).toBe("c");
      expect(outer[2].textContent).toBe("d");
    });
  });

  it("shows a fence that opens on an item's own line as a block of that item, and ends the list after its closer", () => {
    const root = shown("Run:\n- ```sh\n npm ci\n ```\n\nDone. **#12** is next.");
    expect(all(root, "ul > li > pre")).toEqual(["```sh\nnpm ci\n```"]);
    expect(all(root, "ul > li")).toHaveLength(1);
    expect(all(root, ":scope > div > p")).toEqual(["Run:", "Done. #12 is next."]);
    expect(all(root, "strong")).toEqual(["#12"]);
  });

  it("keeps a dash line inside a fence that opens on an item's own line as code", () => {
    const root = shown("- ```yaml\n  - run: x\n  ```\n- b");
    expect(all(root, "pre")).toEqual(["```yaml\n- run: x\n```"]);
    expect(root.querySelectorAll("ul ul")).toHaveLength(0);
    expect(all(root, ":scope > div > ul > li")).toEqual(["```yaml\n- run: x\n```", "b"]);
  });

  it("keeps an item's fence whole up to its closer when an unindented code line starts with a dash in a numbered list", () => {
    const root = shown("1. Run:\n\n   ```yaml\nsteps:\n- run: x\n   ```\n2. Next");
    expect(all(root, "pre")).toEqual(["```yaml\nsteps:\n- run: x\n```"]);
    expect(root.querySelectorAll("ol ul, ul")).toHaveLength(0);
    expect(all(root, ":scope > div > ol > li")).toEqual(["Run:```yaml\nsteps:\n- run: x\n```", "Next"]);
  });

  it("keeps a later paragraph of two lines in the outer item after a nested list", () => {
    const root = shown("1. Deploy\n   - run fmt\n\n   Then wait\n   for CI.\n2. Check");
    const lists = root.querySelectorAll(":scope > div > ol");
    expect(lists).toHaveLength(1);
    expect(lists[0].children).toHaveLength(2);
    expect(all(lists[0], ":scope > li:first-child > p")).toEqual(["Then wait\nfor CI."]);
    expect(all(root, "ol ul > li")).toEqual(["run fmt"]);
    expect(lists[0].children[1].textContent).toBe("Check");
  });

  it("shows a paragraph and then a fence after blank lines under a two-digit item as parts of that item", () => {
    const root = shown("10. Deploy:\n\n    Run this:\n\n    ```yaml\n    - run: x\n    ```\n11. Check");
    const items = root.querySelectorAll(":scope > div > ol > li");
    expect(items).toHaveLength(2);
    expect(all(items[0], ":scope > p")).toEqual(["Run this:"]);
    expect(all(items[0], ":scope > pre")).toEqual(["```yaml\n- run: x\n```"]);
    expect(root.querySelectorAll("ol ul, :scope > div > p")).toHaveLength(0);
    expect(items[1].textContent).toBe("Check");
  });

  it("shows a paragraph and then a fence after blank lines under a nested item as parts of that item", () => {
    const root = shown("- a\n  - b\n\n    Run this:\n\n    ```yaml\n    - run: x\n    ```\n- c");
    expect(all(root, "ul ul > li > p")).toEqual(["Run this:"]);
    expect(all(root, "ul ul > li > pre")).toEqual(["```yaml\n- run: x\n```"]);
    expect(root.querySelectorAll("ul ul ul, :scope > div > p")).toHaveLength(0);
    expect(root.querySelector(":scope > div > ul")?.children).toHaveLength(2);
  });

  it("ends a list at a paragraph after a blank line that is not indented to the item's text", () => {
    const root = shown("10. Deploy\n\n  Then rest");
    expect(all(root, "ol > li")).toEqual(["Deploy"]);
    expect(all(root, ":scope > div > p")).toEqual(["  Then rest"]);
  });

  it("ends a list at a heading after a blank line, even one indented to the item's text", () => {
    const root = shown("1. Deploy\n\n   # Next steps\n2. Check");
    expect(all(root, "h3")).toEqual(["Next steps"]);
    expect(all(root, "ol > li")).toEqual(["Deploy", "Check"]);
  });

  it("keeps an item's fence whole when its code is not indented, and goes on with the list after it", () => {
    const root = shown("1. Run:\n\n   ```\nnpm ci\n   ```\n2. Next\n\nDone");
    expect(all(root, "pre")).toEqual(["```\nnpm ci\n```"]);
    expect(all(root, ":scope > div > ol > li")).toEqual(["Run:```\nnpm ci\n```", "Next"]);
    expect(all(root, ":scope > div > p")).toEqual(["Done"]);
  });

  it("keeps a list with blank lines between its items and before a nested bullet as one list", () => {
    const root = shown("1. Answer #12\n\n   - run `cargo fmt`\n\n2. Retry #14");
    const lists = root.querySelectorAll(":scope > div > ol");
    expect(lists).toHaveLength(1);
    expect(lists[0].children).toHaveLength(2);
    expect(all(lists[0], ":scope > li:first-child > ul > li")).toEqual(["run cargo fmt"]);
    expect(lists[0].children[1].textContent).toBe("Retry #14");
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

  it("keeps a number other than one that ends a line inside the paragraph, and starts a list at one", () => {
    const root = shown("The last good run was number\n14. It passed.\n\nSteps:\n1. one");
    expect(all(root, "p")).toEqual(["The last good run was number\n14. It passed.", "Steps:"]);
    expect(all(root, "ol > li")).toEqual(["one"]);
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

  it("closes a bold on the nearest opener before it, leaving an unclosed one as typed", () => {
    const root = shown("**unclosed and **#12** waits");
    expect(all(root, "strong")).toEqual(["#12"]);
    expect(root.textContent).toBe("**unclosed and #12 waits");
  });

  it("keeps a glob's stars as typed and still bolds a later bold", () => {
    const root = shown("Changed src/**/x.ts and **two** tests");
    expect(all(root, "strong")).toEqual(["two"]);
    expect(root.textContent).toBe("Changed src/**/x.ts and two tests");
  });

  it("nests a bold inside a bold", () => {
    const root = shown("**a **b** c**");
    expect(all(root, "strong")).toEqual(["a b c", "b"]);
    expect(root.querySelector("strong strong")?.textContent).toBe("b");
  });

  it.each(["src/**/*.ts and test/**/*.ts", "2**10 and 2**20", "Pass f(**opts) and then g(**kw) here", "Changed crates/**, web/** only", "See crates/**; then web/**.", 'Set paths to "crates/**", "web/**" only', "Paths [crates/**] or {web/**} or docs/**? or “ops/**”", "Paths “src/**” and web/** too", "Ignore src/**. Then web/** too", "Match src/**: then web/** too", "Changed src/**.ts and test/**.ts", "src/**:dest/**", "(see crates/**.) and (web/**.)", "Branches release/**, hotfix-** only", "Changed crates/**, web/src/Reply** only", "Ignore **/node_modules/** here", "Changed src/**Spec.ts and test/**.ts", "Match src/a**/**, web/b** only", "Branches hotfix-**, release-** only", "Ignore **/*.snap and hotfix-** too", "Ignore **/*.snap and tmp_** too", "Ignore **/x/ and web/** too", 'Globs ("**", "web/**") only', "Paths (**, web/**) only", 'Branches "hotfix-**", "release-**" only'])("leaves stars in a path, a number or a call as typed: %s", (text) => {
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
    ["Access is **read**/**write**/**admin**", ["read", "write", "admin"], "Access is read/write/admin"],
    ["Waiting on **#12**/**#14**/**#15**", ["#12", "#14", "#15"], "Waiting on #12/#14/#15"],
    ["Check the **API**/**CLI**s", ["API", "CLI"], "Check the API/CLIs"],
    ["Copy **.env** and **:wq** to quit", [".env", ":wq"], "Copy .env and :wq to quit"],
    ["Copy **.env**/**.env.local** first", [".env", ".env.local"], "Copy .env/.env.local first"],
    ['Pick **"Retry"**/**"Skip"**', ['"Retry"', '"Skip"'], 'Pick "Retry"/"Skip"'],
    ['**"a"**/**"b"**', ['"a"', '"b"'], '"a"/"b"'],
    ["Access is read/**write**", ["write"], "Access is read/write"],
    ["**Note** src/**.ts and test** too", ["Note"], "Note src/**.ts and test** too"],
    ["Modes are `read`/**`write`**", ["write"], "Modes are read/write"],
    ['Pick Retry/**"Skip"**', ['"Skip"'], 'Pick Retry/"Skip"'],
    ["Open **/director** now", ["/director"], "Open /director now"],
    ["Look in **crates/foundryd/** first", ["crates/foundryd/"], "Look in crates/foundryd/ first"],
    ["**/director:** shows the thread", ["/director:"], "/director: shows the thread"],
    ["- **/director:** shows the thread", ["/director:"], "/director: shows the thread"],
    ["**/director (new)** is live", ["/director (new)"], "/director (new) is live"],
    ["Open **/director (new)** now", ["/director (new)"], "Open /director (new) now"],
    ["Run **/help.** first", ["/help."], "Run /help. first"],
    ["Copy the file (**.env**) first", [".env"], "Copy the file (.env) first"],
    ["Copy the env file (**.env.local**) first", [".env.local"], "Copy the env file (.env.local) first"],
    ["Copy [**.env**] first", [".env"], "Copy [.env] first"],
    ['Copy "**.env**" first', [".env"], 'Copy ".env" first'],
    ["Copy “**:wq**” to quit", [":wq"], "Copy “:wq” to quit"],
  ])("bolds a word next to a slash or a suffix, and still leaves a glob or a power as typed: %s", (text, strong, plain) => {
    const root = shown(text);
    expect(all(root, "strong")).toEqual(strong);
    expect(root.textContent).toBe(plain);
  });

  it("shows a long reply of unclosed bold quickly", () => {
    const text = "**a ".repeat(20000);
    const started = performance.now();
    const root = shown(text);
    expect(performance.now() - started).toBeLessThan(1000);
    expect(root.textContent).toBe(text);
  });

  it.each([
    ["items that open fences", (count: number) => "- ```\n".repeat(count)],
    ["items that open fences before one closer on the margin", (count: number) => `${"- ```sh\n".repeat(count)}\`\`\``],
  ])("parses a long reply of %s without mounting it, in time that grows with its length", (_, reply: (count: number) => string) => {
    const timed = (count: number) => {
      const text = reply(count);
      const spent = [0, 1, 2].map(() => {
        const started = performance.now();
        const element = ReplyText({ text });
        const took = performance.now() - started;
        expect(element.props.children).toHaveLength(1);
        return took;
      });
      return Math.min(...spent);
    };
    timed(500);
    const small = timed(5000);
    const large = timed(20000);
    expect(large).toBeLessThan(1000);
    expect(large).toBeLessThan(Math.max(8 * small, 40));
  });

  it("shows nothing for an empty reply", () => {
    expect(shown("").textContent).toBe("");
  });
});
