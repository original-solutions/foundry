import { render, screen, fireEvent } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { NameField } from "./NameField";

function field(onLeave?: () => void) {
  return render(<NameField label="Session name" text="fix" onText={vi.fn()} busy={false} onSave={vi.fn()} onCancel={vi.fn()} onLeave={onLeave} />);
}

describe("NameField", () => {
  it("takes the keyboard as it mounts, with its text selected", () => {
    field();
    const input = screen.getByRole<HTMLInputElement>("textbox", { name: "Session name" });
    expect(document.activeElement).toBe(input);
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe(input.value.length);
  });

  it("calls onLeave when the field is left, even right after it mounts", () => {
    const onLeave = vi.fn();
    field(onLeave);
    fireEvent.blur(screen.getByRole("textbox", { name: "Session name" }));
    expect(onLeave).toHaveBeenCalledTimes(1);
  });
});
