import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Switch, SwitchTrack } from "./Switch";

const track = (el: HTMLElement) => el.parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;

describe("Switch", () => {
  it("is one switch with its accessible name, reading on, its track and dot in the --set-* accent", () => {
    render(<Switch label="Cards" checked onChange={() => {}} />);
    const sw = screen.getByRole("switch", { name: "Cards" }) as HTMLInputElement;
    expect(sw.checked).toBe(true);
    expect(sw.disabled).toBe(false);
    expect(track(sw).hasAttribute("data-checked")).toBe(true);
    expect(track(sw).getAttribute("aria-hidden")).toBe("true");
    expect(track(sw).className).toContain("bg-(--set-accent)/20");
    expect(track(sw).firstElementChild!.className).toContain("bg-(--set-accent)");
  });

  it("reads off on the --set-* raised track with a muted dot", () => {
    render(<Switch label="Cards" checked={false} onChange={() => {}} />);
    const sw = screen.getByRole("switch", { name: "Cards" }) as HTMLInputElement;
    expect(sw.checked).toBe(false);
    expect(track(sw).hasAttribute("data-checked")).toBe(false);
    expect(track(sw).className).toContain("bg-(--set-raised)");
    expect(track(sw).firstElementChild!.className).toContain("bg-(--set-muted)");
  });

  it("toggles on a click, and says the new state", () => {
    const onChange = vi.fn();
    render(<Switch label="Cards" checked={false} onChange={onChange} />);
    fireEvent.click(screen.getByRole("switch", { name: "Cards" }));
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("toggles from the keyboard with Enter, on and back off", () => {
    const onChange = vi.fn();
    const { rerender } = render(<Switch label="Cards" checked={false} onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Cards" });
    sw.focus();
    expect(fireEvent.keyDown(sw, { key: "Enter" })).toBe(false);
    expect(onChange).toHaveBeenLastCalledWith(true);
    rerender(<Switch label="Cards" checked onChange={onChange} />);
    fireEvent.keyDown(sw, { key: "Enter" });
    expect(onChange).toHaveBeenLastCalledWith(false);
    fireEvent.keyDown(sw, { key: "a" });
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("is disabled: dimmed, not toggled by a click or the keyboard", () => {
    const onChange = vi.fn();
    render(<Switch label="Desktop" checked={false} disabled onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Desktop" }) as HTMLInputElement;
    expect(sw.disabled).toBe(true);
    expect(track(sw).className).toContain("opacity-40");
    fireEvent.click(sw);
    fireEvent.keyDown(sw, { key: "Enter" });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("draws words beside a compact track, all of it the switch, dimmed together when off limits", () => {
    const { rerender } = render(<Switch label="Nightly" checked size="compact" tone="power" onChange={() => {}}>On</Switch>);
    const sw = screen.getByRole("switch", { name: "Nightly" });
    expect(sw.parentElement!.textContent).toBe("On");
    expect(track(sw).className).toContain("w-9");
    expect(track(sw).className).toContain("bg-(--set-ok)");
    rerender(<Switch label="Nightly" checked={false} disabled size="compact" tone="power" onChange={() => {}}>Off</Switch>);
    expect(track(sw).className).not.toContain("--set-err");
    expect(track(sw).className).toContain("opacity-40");
    expect(screen.getByText("Off").className).toContain("opacity-40");
  });

  it("takes an id, so a label elsewhere names it", () => {
    render(
      <>
        <label htmlFor="s1">Pause claims</label>
        <Switch id="s1" label="Pause claims" checked={false} onChange={() => {}} />
      </>,
    );
    expect((screen.getByLabelText("Pause claims") as HTMLInputElement).checked).toBe(false);
  });
});

describe("SwitchTrack", () => {
  it("draws only the track, hidden from assistive tech, for a caller that is the switch itself", () => {
    const { container } = render(<SwitchTrack checked={false} disabled />);
    const drawn = container.querySelector<HTMLElement>("[data-switch-track]")!;
    expect(drawn.getAttribute("aria-hidden")).toBe("true");
    expect(drawn.className).toContain("opacity-40");
    expect(screen.queryByRole("switch")).toBeNull();
  });
});
