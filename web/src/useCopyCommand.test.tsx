import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useCopyCommand } from "./useCopyCommand";

function Command({ text }: { text: string }) {
  const { copied, command, copy, forget } = useCopyCommand();
  return (
    <>
      <code ref={command}>{text}</code>
      <button onClick={() => void copy(text)}>Copy</button>
      <button onClick={forget}>Forget</button>
      <output>{copied ?? "none"}</output>
    </>
  );
}

const said = () => screen.getByRole("status").textContent;

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.getSelection()?.removeAllRanges();
});

it("copies the command through the clipboard, and forgets it was copied when told to", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  render(<Command text="foundryd join x" />);
  expect(said()).toBe("none");
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  await waitFor(() => expect(said()).toBe("copied"));
  expect(writeText).toHaveBeenCalledWith("foundryd join x");
  act(() => screen.getByRole("button", { name: "Forget" }).click());
  expect(said()).toBe("none");
});

it.each([
  ["has no clipboard", undefined],
  ["refuses the clipboard", { writeText: async () => Promise.reject(new DOMException("denied", "NotAllowedError")) }],
])("selects the command when the page %s", async (_, clipboard) => {
  vi.stubGlobal("navigator", { ...navigator, clipboard });
  render(<Command text="foundryd join x" />);
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  await waitFor(() => expect(said()).toBe("selected"));
  expect(window.getSelection()?.toString()).toBe("foundryd join x");
});
