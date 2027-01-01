import { fireEvent, render, screen } from "@testing-library/react";
import { DropdownMenu } from "radix-ui";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { Modal, useReturnFocus } from "./Modal";

describe("Modal", () => {
  for (const wide of [false, true]) {
    it(`${wide ? "wide" : "plain"}: shows above the drawer and other dialogs, and scrolls when taller than the window`, () => {
      render(
        <Modal open onOpenChange={() => {}} title="T" description="D" wide={wide}>
          body
        </Modal>,
      );

      const dialog = screen.getByRole("dialog", { name: "T" });
      expect(dialog.classList).toContain("z-50");
      expect(dialog.classList).toContain("max-h-[calc(100dvh-1.5rem)]");
      expect(dialog.classList).toContain("overflow-y-auto");

      const overlay = dialog.previousElementSibling;
      expect(overlay?.classList).toContain("fixed");
      expect(overlay?.classList).toContain("inset-0");
      expect(overlay?.classList).toContain("z-50");
    });
  }

  for (const autoFocus of [false, true])
  it(`puts the keyboard back on what opened it when it closes, though it has no trigger of its own${autoFocus ? ", when a field inside takes the keyboard as it opens" : ""}`, async () => {
    function Opener() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            Open it
          </button>
          <Modal open={open} onOpenChange={setOpen} title="T" description="D">
            <input aria-label="Inside" autoFocus={autoFocus} />
          </Modal>
        </>
      );
    }
    render(<Opener />);
    const opener = screen.getByRole("button", { name: "Open it" });
    opener.focus();
    fireEvent.click(opener);
    const dialog = await screen.findByRole("dialog", { name: "T" });
    expect(dialog.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await screen.findByRole("button", { name: "Open it" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("puts the keyboard back on what opened the page's first dialog", async () => {
    vi.resetModules();
    const first = await import("./Modal");
    function Opener() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            Open it
          </button>
          {open && (
            <first.Modal open onOpenChange={setOpen} title="T" description="D">
              <input aria-label="Inside" />
            </first.Modal>
          )}
        </>
      );
    }
    render(<Opener />);
    const opener = screen.getByRole("button", { name: "Open it" });
    opener.focus();
    fireEvent.click(opener);
    await screen.findByRole("dialog", { name: "T" });
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("puts the keyboard back on what opened it after a long pass through its fields and menus", async () => {
    function Opener() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            Open it
          </button>
          <Modal open={open} onOpenChange={setOpen} title="T" description="D">
            <input aria-label="First" />
            <input aria-label="Second" />
            <DropdownMenu.Root modal={false}>
              <DropdownMenu.Trigger>Pick</DropdownMenu.Trigger>
              <DropdownMenu.Portal>
                <DropdownMenu.Content>
                  <DropdownMenu.Item>One</DropdownMenu.Item>
                  <DropdownMenu.Item>Two</DropdownMenu.Item>
                </DropdownMenu.Content>
              </DropdownMenu.Portal>
            </DropdownMenu.Root>
          </Modal>
        </>
      );
    }
    render(<Opener />);
    const opener = screen.getByRole("button", { name: "Open it" });
    opener.focus();
    fireEvent.click(opener);
    await screen.findByRole("dialog", { name: "T" });
    for (let pass = 0; pass < 15; pass++) for (const label of ["First", "Second"]) screen.getByLabelText(label).focus();
    fireEvent.pointerDown(screen.getByRole("button", { name: "Pick" }), { button: 0, ctrlKey: false, pointerType: "mouse" });
    await screen.findByRole("menu");
    for (let pass = 0; pass < 15; pass++) for (const name of ["One", "Two"]) screen.getByRole("menuitem", { name }).focus();
    fireEvent.click(screen.getByRole("menuitem", { name: "Two" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Pick" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("puts the keyboard back on what opened it inside another dialog after a long pass through its fields", async () => {
    function Opener() {
      const [outer, setOuter] = useState(false);
      const [inner, setInner] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOuter(true)}>
            Open outer
          </button>
          <Modal open={outer} onOpenChange={setOuter} title="Outer" description="D">
            <input aria-label="Before" />
            <button type="button" onClick={() => setInner(true)}>
              Open inner
            </button>
            <Modal open={inner} onOpenChange={setInner} title="Inner" description="D">
              <input aria-label="First" />
              <input aria-label="Second" />
            </Modal>
          </Modal>
        </>
      );
    }
    render(<Opener />);
    const page = screen.getByRole("button", { name: "Open outer" });
    page.focus();
    fireEvent.click(page);
    await screen.findByRole("dialog", { name: "Outer" });
    for (let pass = 0; pass < 15; pass++) for (const name of ["Before", "Open inner"]) (name === "Before" ? screen.getByLabelText(name) : screen.getByRole("button", { name })).focus();
    const opener = screen.getByRole("button", { name: "Open inner" });
    fireEvent.click(opener);
    await screen.findByRole("dialog", { name: "Inner" });
    for (let pass = 0; pass < 15; pass++) for (const label of ["First", "Second"]) screen.getByLabelText(label).focus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog", { name: "Inner" })).toBeNull();
    expect(document.activeElement).toBe(opener);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(page);
  });

  for (const passes of [1, 15])
  for (const others of [true, false])
  it(`keeps the keyboard in the dialog around it when what opened it has gone, ${passes === 1 ? "at once" : "after a long pass"}, ${others ? "with" : "without"} another field there`, async () => {
    function Opener() {
      const [outer, setOuter] = useState(false);
      const [inner, setInner] = useState(false);
      const [done, setDone] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOuter(true)}>
            Open outer
          </button>
          <Modal open={outer} onOpenChange={setOuter} title="Outer" description="D">
            {others && <input aria-label="Before" />}
            {!done && (
              <button type="button" onClick={() => setInner(true)}>
                Open inner
              </button>
            )}
            <Modal open={inner} onOpenChange={setInner} title="Inner" description="D">
              <input aria-label="First" />
              <button type="button" onClick={() => setDone(true)}>
                Finish
              </button>
            </Modal>
          </Modal>
        </>
      );
    }
    render(<Opener />);
    const page = screen.getByRole("button", { name: "Open outer" });
    page.focus();
    fireEvent.click(page);
    const outer = await screen.findByRole("dialog", { name: "Outer" });
    const opener = screen.getByRole("button", { name: "Open inner" });
    opener.focus();
    fireEvent.click(opener);
    await screen.findByRole("dialog", { name: "Inner" });
    const finish = screen.getByRole("button", { name: "Finish" });
    for (let pass = 0; pass < passes; pass++) for (const el of [screen.getByLabelText("First"), finish]) el.focus();
    fireEvent.click(finish);
    expect(opener.isConnected).toBe(false);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog", { name: "Inner" })).toBeNull();
    expect(outer.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(page);
  });

  it("puts the keyboard on a menu's trigger when the menu opened a dialog and nothing outside held the keyboard before", async () => {
    function Opener() {
      const [open, setOpen] = useState(false);
      const focus = useReturnFocus();
      return (
        <>
          <DropdownMenu.Root modal={false}>
            <DropdownMenu.Trigger>Card actions</DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content {...focus}>
                <DropdownMenu.Item onSelect={() => setOpen(true)}>Changes</DropdownMenu.Item>
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu.Root>
          <Modal open={open} onOpenChange={setOpen} title="T" description="D">
            <button type="button">Close changes</button>
          </Modal>
        </>
      );
    }
    render(<Opener />);
    (document.activeElement as HTMLElement | null)?.blur();
    const trigger = screen.getByRole("button", { name: "Card actions" });
    fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Changes" }));
    const dialog = await screen.findByRole("dialog", { name: "T" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(dialog.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
