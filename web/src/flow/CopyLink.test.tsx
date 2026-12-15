import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CopyLink, copyText } from "./CopyLink";

const LINK = "https://github.com/o/r/pull/77";

function stubExecCommand(impl: (command: string) => boolean) {
  const exec = vi.fn(impl);
  Object.defineProperty(document, "execCommand", { configurable: true, writable: true, value: exec });
  return exec;
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, "execCommand");
});

async function press(name: string) {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
}

describe("CopyLink", () => {
  it("is a plain button named and titled for what it copies", () => {
    render(<CopyLink url={LINK} what="PR #77" />);
    const button = screen.getByRole("button", { name: "Copy link to PR #77" });
    expect(button.getAttribute("type")).toBe("button");
    expect(button.getAttribute("title")).toBe("Copy link to PR #77");
    expect(button.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("writes the URL to the clipboard and says so for 1.5 seconds", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    render(<CopyLink url={LINK} what="PR #77" />);
    await press("Copy link to PR #77");
    expect(writeText).toHaveBeenCalledWith(LINK);
    const button = screen.getByRole("button", { name: "Copied link to PR #77" });
    expect(button.getAttribute("title")).toBe("Copied link to PR #77");
    expect(button.querySelector("svg")?.getAttribute("class")).toContain("text-(--flow-ok)");
    act(() => vi.advanceTimersByTime(1499));
    expect(screen.getByRole("button", { name: "Copied link to PR #77" })).toBeDefined();
    act(() => vi.advanceTimersByTime(1));
    const back = screen.getByRole("button", { name: "Copy link to PR #77" });
    expect(back.getAttribute("title")).toBe("Copy link to PR #77");
    expect(back.querySelector("svg")?.getAttribute("class")).not.toContain("text-(--flow-ok)");
  });

  it("copies through a selected off-screen textarea when there is no clipboard API, then removes it and refocuses the button", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    const seen: { value: string; selected: string }[] = [];
    const exec = stubExecCommand(() => {
      const area = document.querySelector("textarea");
      if (area) seen.push({ value: area.value, selected: area.value.slice(area.selectionStart, area.selectionEnd) });
      return true;
    });
    render(<CopyLink url={LINK} what="#42" />);
    await press("Copy link to #42");
    expect(exec).toHaveBeenCalledWith("copy");
    expect(seen).toEqual([{ value: LINK, selected: LINK }]);
    expect(document.querySelector("textarea")).toBeNull();
    const button = screen.getByRole("button", { name: "Copied link to #42" });
    expect(document.activeElement).toBe(button);
  });

  it("puts the fallback textarea beside the button, so focus never leaves the row that reveals the button", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    render(
      <div data-testid="row">
        <CopyLink url={LINK} what="#42" />
      </div>,
    );
    const row = screen.getByTestId("row");
    const parents: (HTMLElement | null | undefined)[] = [];
    stubExecCommand(() => {
      parents.push(document.querySelector("textarea")?.parentElement);
      return true;
    });
    await press("Copy link to #42");
    expect(parents).toEqual([row]);
    expect(row.querySelector("textarea")).toBeNull();
  });

  it("gives focus back to the button before it removes the fallback textarea, while focus inside the row still shows the button", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    stubExecCommand(() => {
      document.querySelector("textarea")?.focus();
      return true;
    });
    const focused: (Element | null)[] = [];
    const remove = vi.spyOn(HTMLTextAreaElement.prototype, "remove").mockImplementation(function (this: HTMLTextAreaElement) {
      focused.push(document.activeElement);
      Element.prototype.remove.call(this);
    });
    render(<CopyLink url={LINK} what="#42" />);
    await press("Copy link to #42");
    remove.mockRestore();
    expect(focused).toEqual([screen.getByRole("button", { name: "Copied link to #42" })]);
  });

  it("restarts the 1.5 seconds when it is pressed again", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => {}) } });
    render(<CopyLink url={LINK} what="PR #77" />);
    await press("Copy link to PR #77");
    act(() => vi.advanceTimersByTime(1000));
    await press("Copied link to PR #77");
    act(() => vi.advanceTimersByTime(1499));
    expect(screen.getByRole("button", { name: "Copied link to PR #77" })).toBeDefined();
    act(() => vi.advanceTimersByTime(1));
    expect(screen.getByRole("button", { name: "Copy link to PR #77" })).toBeDefined();
  });

  it("falls back to the textarea when the clipboard API rejects", async () => {
    const writeText = vi.fn(async () => Promise.reject(new Error("not allowed")));
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const exec = stubExecCommand(() => document.querySelector("textarea")?.value === LINK);
    render(<CopyLink url={LINK} what="#42" />);
    await press("Copy link to #42");
    expect(writeText).toHaveBeenCalledWith(LINK);
    expect(exec).toHaveBeenCalledWith("copy");
    expect(screen.getByRole("button", { name: "Copied link to #42" })).toBeDefined();
  });

  it.each([
    ["returns false", () => false],
    [
      "throws",
      () => {
        throw new Error("no");
      },
    ],
  ])("says it could not copy for 1.5 seconds when execCommand %s", async (_, impl) => {
    vi.useFakeTimers();
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    stubExecCommand(impl);
    render(<CopyLink url={LINK} what="#42" />);
    await press("Copy link to #42");
    const button = screen.getByRole("button", { name: "Could not copy link to #42" });
    expect(button.getAttribute("title")).toBe("Could not copy link to #42");
    expect(button.querySelector("svg")?.getAttribute("class")).toContain("text-(--flow-err)");
    expect(document.querySelector("textarea")).toBeNull();
    act(() => vi.advanceTimersByTime(1500));
    expect(screen.getByRole("button", { name: "Copy link to #42" }).getAttribute("title")).toBe("Copy link to #42");
  });

  it("takes no space at rest with a fine pointer, and shows on hover of the card or the head row, or focus inside the head row, as a 12 px glyph", () => {
    render(<CopyLink url={LINK} what="#42" />);
    const button = screen.getByRole("button", { name: "Copy link to #42" });
    const classes = button.className.split(" ");
    for (const c of ["hidden", "group-hover/card:inline-flex", "group-hover/head:inline-flex", "group-focus-within/head:inline-flex", "p-1", "-my-1", "text-(--flow-muted)", "hover:text-(--flow-text)"]) expect(classes).toContain(c);
    expect(classes.some((c) => c.startsWith("opacity-"))).toBe(false);
    expect(classes.some((c) => c.startsWith("focus:") || c.startsWith("group-focus/card"))).toBe(false);
    expect(button.querySelector("svg")?.getAttribute("class")?.split(" ")).toContain("size-3");
  });

  it("always shows under a coarse pointer at any width as a 40 px box with a 14 px glyph, margined to keep the row's height", () => {
    render(<CopyLink url={LINK} what="#42" />);
    const button = screen.getByRole("button", { name: "Copy link to #42" });
    const classes = button.className.split(" ");
    for (const c of ["pointer-coarse:inline-flex", "pointer-coarse:size-10", "pointer-coarse:p-0", "pointer-coarse:-my-[14px]", "items-center", "justify-center"]) expect(classes).toContain(c);
    expect(button.querySelector("svg")?.getAttribute("class")?.split(" ")).toContain("pointer-coarse:size-3.5");
    expect([...classes, ...(button.querySelector("svg")?.getAttribute("class")?.split(" ") ?? [])].filter((c) => c.includes(":pointer-coarse:"))).toEqual([]);
  });
});

describe("copyText", () => {
  it("writes the text through the clipboard API and says it copied", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const exec = stubExecCommand(() => true);
    expect(await copyText(LINK)).toBe(true);
    expect(writeText).toHaveBeenCalledWith(LINK);
    expect(exec).not.toHaveBeenCalled();
  });

  it("with no element to sit beside, copies through a selected off-screen textarea in the body, then removes it and gives focus back", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    render(<input aria-label="before" />);
    const before = screen.getByRole("textbox", { name: "before" });
    before.focus();
    const seen: { parent: HTMLElement | null; selected: string }[] = [];
    stubExecCommand(() => {
      const area = document.querySelector("textarea");
      if (area) seen.push({ parent: area.parentElement, selected: area.value.slice(area.selectionStart, area.selectionEnd) });
      return true;
    });
    expect(await copyText(LINK)).toBe(true);
    expect(seen).toEqual([{ parent: document.body, selected: LINK }]);
    expect(document.querySelector("textarea")).toBeNull();
    expect(document.activeElement).toBe(before);
  });

  it("says it could not copy when the clipboard API refuses and execCommand fails", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => Promise.reject(new Error("no"))) } });
    stubExecCommand(() => false);
    expect(await copyText(LINK)).toBe(false);
    expect(document.querySelector("textarea")).toBeNull();
  });
});
