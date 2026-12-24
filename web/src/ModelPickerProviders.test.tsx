import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import type { SessionProvider } from "./accounts";
import { EffortPicker } from "./EffortPicker";
import { ModelPicker } from "./ModelPicker";

function Picker({ models, offered = true, missing, keepOpen, onModel = () => {} }: { models?: string[]; offered?: boolean; missing?: string; keepOpen?: boolean; onModel?: (model: string) => void }) {
  const [provider, setProvider] = useState<SessionProvider>("claude");
  const [model, setModel] = useState("");
  const pick = (next: string) => {
    setModel(next);
    onModel(next);
  };
  return (
    <ModelPicker
      model={provider === "codex" ? model : "opus"}
      onModel={pick}
      keepOpen={keepOpen}
      models={provider === "codex" ? models : undefined}
      providers={{ current: provider, offered, missing, onPick: setProvider }}
      trigger={() => <button type="button">Pick</button>}
    />
  );
}

async function open() {
  fireEvent.click(screen.getByRole("button", { name: "Pick" }));
  return within(await screen.findByTestId("model-picker-popover"));
}

const rows = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent);

describe("the model picker's providers", () => {
  it("offers each provider with its own models and stays open on the choice", async () => {
    render(<Picker models={["gpt-5-codex", "gpt-5-mini"]} />);
    const popover = await open();
    expect(rows(popover)).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    expect(popover.getByRole("button", { name: "Codex" }).getAttribute("aria-pressed")).toBe("true");
    expect(rows(popover)).toEqual(["gpt-5-codex", "gpt-5-mini"]);
    expect(popover.queryByRole("button", { name: "Custom model…" })).toBeNull();
  });

  it("offers no custom model beside the ones a provider reports, picked or not", async () => {
    render(<Picker models={["gpt-5-codex", "gpt-5-mini"]} keepOpen />);
    const popover = await open();
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    expect(popover.queryByRole("textbox", { name: "Custom model" })).toBeNull();
    fireEvent.click(popover.getByRole("button", { name: "gpt-5-codex" }));
    expect(popover.getByRole("button", { name: "gpt-5-codex" }).getAttribute("aria-pressed")).toBe("true");
    expect(popover.queryByRole("textbox", { name: "Custom model" })).toBeNull();
    expect(popover.queryByRole("button", { name: "Custom model…" })).toBeNull();
  });

  it("finds a reported model by the search", async () => {
    render(<Picker models={["gpt-5-codex", "gpt-5-mini"]} />);
    const popover = await open();
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    fireEvent.change(popover.getByRole("textbox", { name: "Search models" }), { target: { value: "MINI" } });
    expect(rows(popover)).toEqual(["gpt-5-mini"]);
  });

  it("takes a free name as it is typed when the provider reports no model, and closes on Enter", async () => {
    const onModel = vi.fn();
    render(<Picker models={[]} onModel={onModel} />);
    const popover = await open();
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    const name = popover.getByRole<HTMLInputElement>("textbox", { name: "Model" });
    fireEvent.change(name, { target: { value: "gpt-next" } });
    expect(onModel).toHaveBeenLastCalledWith("gpt-next");
    expect(name.value).toBe("gpt-next");
    expect(popover.queryByRole("group", { name: "Models" })).toBeNull();
    fireEvent.keyDown(name, { key: "Enter" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
  });

  it("keeps the one name, with why the other is missing under it", async () => {
    render(<Picker offered={false} missing="Codex is not installed on foundry-w4." />);
    const popover = await open();
    expect(popover.getByTestId("provider").textContent).toBe("Claude");
    expect(popover.getByText("Codex is not installed on foundry-w4.")).toBeDefined();
    expect(popover.queryByRole("group", { name: "Provider" })).toBeNull();
  });
});

describe("the effort picker's own list", () => {
  const options = () => [...screen.getByRole<HTMLSelectElement>("combobox", { name: "Effort" }).options].map((o) => o.textContent);

  it("offers only the efforts it is given, and marks another as not a known one", () => {
    const { rerender } = render(<EffortPicker aria-label="Effort" efforts={["low", "high"]} value="high" onChange={vi.fn()} />);
    expect(options()).toEqual(["low", "high"]);
    rerender(<EffortPicker aria-label="Effort" efforts={["low", "high"]} value="max" onChange={vi.fn()} />);
    expect(options()).toHaveLength(3);
    expect(options().join()).toContain("not a known effort");
  });
});
