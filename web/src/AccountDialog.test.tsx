import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Select } from "./AccountDialog";

afterEach(cleanup);

function machineSelect({ shown, disabled }: { shown?: string; disabled?: boolean }) {
  render(<Select label="Machine" shown={shown} empty="Pick a machine" options={[{ value: "w4", label: "foundry-w4" }]} picked={shown === undefined ? [] : ["w4"]} disabled={disabled} onPick={() => undefined} />);
  const trigger = screen.getByRole<HTMLButtonElement>("button", { name: `Machine ${shown ?? "Pick a machine"}` });
  return { trigger, field: trigger.className.split(" "), words: screen.getByText(shown ?? "Pick a machine").className.split(" ") };
}

const cardFill = "enabled:bg-(--set-card)";
const dimWords = "text-(--set-dim)";

describe("the trigger of a Select", () => {
  it("has the card fill and full-strength words while it is enabled and nothing is chosen", () => {
    const { trigger, field, words } = machineSelect({});
    expect(trigger.disabled).toBe(false);
    expect(field).toEqual(expect.arrayContaining([cardFill, "text-(--set-text)"]));
    expect(words).not.toContain(dimWords);
  });

  it("keeps the field's own fill once something is chosen", () => {
    const { field, words } = machineSelect({ shown: "foundry-w4" });
    expect(field).toEqual(expect.arrayContaining(["bg-(--set-bg)", "text-(--set-text)"]));
    expect(field).not.toContain(cardFill);
    expect(words).not.toContain(dimWords);
  });

  it("is faded and dim on the field's own fill while it is disabled with nothing chosen", () => {
    const { trigger, field, words } = machineSelect({ disabled: true });
    expect(trigger.disabled).toBe(true);
    expect(field).toEqual(expect.arrayContaining(["bg-(--set-bg)", "disabled:opacity-50"]));
    expect(field.filter((name) => name.endsWith("bg-(--set-card)") && !/^(enabled|max-md):/.test(name))).toEqual([]);
    expect(words).toContain(dimWords);
  });

  it("is faded while it is disabled with a choice", () => {
    const { trigger, field, words } = machineSelect({ shown: "foundry-w4", disabled: true });
    expect(trigger.disabled).toBe(true);
    expect(field).toEqual(expect.arrayContaining(["bg-(--set-bg)", "disabled:opacity-50"]));
    expect(words).not.toContain(dimWords);
  });

  it.each([{}, { shown: "foundry-w4" }, { disabled: true }, { shown: "foundry-w4", disabled: true }])("shows a hand only while it is enabled: %o", (state) => {
    const { field } = machineSelect(state);
    expect(field.filter((name) => name.includes("cursor-"))).toEqual(["enabled:cursor-pointer"]);
  });
});
