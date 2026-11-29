import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { Modal } from "./Modal";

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
});
