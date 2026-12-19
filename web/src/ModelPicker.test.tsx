import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ModelPicker } from "./ModelPicker";

function picker(model: string, onModel = vi.fn(), extra: { keepOpen?: boolean; disabled?: boolean } = {}) {
  render(
    <ModelPicker model={model} onModel={onModel} trigger={() => <button type="button">{`Model ${model}`}</button>} {...extra}>
      <p>below the models</p>
    </ModelPicker>,
  );
  return onModel;
}

async function open(model: string) {
  fireEvent.click(screen.getByRole("button", { name: `Model ${model}` }));
  return within(await screen.findByTestId("model-picker-popover"));
}

const models = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button");

describe("ModelPicker", () => {
  it("lists the known models, fable among them, with the stored one pressed, and what it is given below them", async () => {
    picker("sonnet");
    const popover = await open("sonnet");
    expect(models(popover).map((m) => m.textContent)).toEqual(["opus", "sonnet", "haiku", "fable"]);
    expect(models(popover).map((m) => m.getAttribute("aria-pressed"))).toEqual(["false", "true", "false", "false"]);
    expect(popover.getByRole("button", { name: "Custom model…" })).toBeDefined();
    expect(popover.getByText("below the models")).toBeDefined();
  });

  it("opens a stored model outside the known list as Custom, with the value filled in", async () => {
    picker("claude-sonnet-5-5[1m]");
    const popover = await open("claude-sonnet-5-5[1m]");
    expect(models(popover).map((m) => m.textContent)).toEqual(["opus", "sonnet", "haiku", "fable"]);
    expect(models(popover).filter((m) => m.getAttribute("aria-pressed") === "true")).toEqual([]);
    expect(popover.getByRole<HTMLInputElement>("textbox", { name: "Custom model" }).value).toBe("claude-sonnet-5-5[1m]");
    expect(popover.queryByRole("button", { name: "Custom model…" })).toBeNull();
  });

  it("hands up a picked model and closes", async () => {
    const onModel = picker("opus");
    fireEvent.click((await open("opus")).getByRole("button", { name: "fable" }));
    expect(onModel).toHaveBeenCalledWith("fable");
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
  });

  it("hands up a custom model typed on Enter", async () => {
    const onModel = picker("opus");
    const popover = await open("opus");
    fireEvent.click(popover.getByRole("button", { name: "Custom model…" }));
    const input = popover.getByRole("textbox", { name: "Custom model" });
    fireEvent.change(input, { target: { value: "claude-opus-4-1" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onModel).toHaveBeenCalledWith("claude-opus-4-1");
  });

  it("stays open after a pick when asked to", async () => {
    const onModel = picker("opus", vi.fn(), { keepOpen: true });
    fireEvent.click((await open("opus")).getByRole("button", { name: "haiku" }));
    expect(onModel).toHaveBeenCalledWith("haiku");
    expect(screen.getByTestId("model-picker-popover")).toBeDefined();
  });

  it("does not open while disabled", () => {
    picker("opus", vi.fn(), { disabled: true });
    fireEvent.click(screen.getByRole("button", { name: "Model opus" }));
    expect(screen.queryByTestId("model-picker-popover")).toBeNull();
  });
});
