import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { PowerSwitch, Switch, SwitchTrack, type SwitchTone } from "./Switch";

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

  it("is drawn filled in the solid tone, and points to what describes it", () => {
    const { rerender } = render(<Switch label="Relay" describedBy="help note" tone="solid" checked onChange={() => {}} />);
    const sw = screen.getByRole("switch", { name: "Relay" });
    expect(sw.getAttribute("aria-describedby")).toBe("help note");
    expect(track(sw).className.split(" ")).toEqual(expect.arrayContaining(["h-[26px]", "w-[46px]", "bg-(--set-accent)"]));
    expect(track(sw).firstElementChild!.className).toContain("bg-(--set-on-accent)");
    rerender(<Switch label="Relay" tone="solid" checked={false} onChange={() => {}} />);
    expect(track(sw).className.split(" ")).toContain("bg-(--set-bg)");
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

describe("the experiment tone", () => {
  const drawn = (checked: boolean, tone: SwitchTone) => {
    const { container } = render(<SwitchTrack checked={checked} tone={tone} />);
    return container.querySelector<HTMLElement>("[data-switch-track]")!;
  };

  it("is green while on and plain while off", () => {
    const on = drawn(true, "experiment");
    expect(on.className).toContain("border-(--set-ok-text)");
    expect(on.firstElementChild!.className).toContain("bg-(--set-ok)");
    const off = drawn(false, "experiment");
    expect(off.className).toContain("border-(--set-dim)");
    expect(off.firstElementChild!.className).toContain("bg-(--set-muted)");
  });

  it("keeps one size on a phone, as the solid tone does, where the accent and status tones grow", () => {
    for (const tone of ["experiment", "solid"] as const) expect(drawn(true, tone).outerHTML).not.toContain("max-sm:");
    for (const tone of ["accent", "status"] as const) {
      const grows = drawn(true, tone);
      expect(grows.className).toContain("max-sm:h-8 max-sm:w-14");
      expect(grows.firstElementChild!.className).toContain("max-sm:translate-x-6");
    }
  });
});

describe("PowerSwitch", () => {
  it("says On or Off beside its track, and toggles on a click", () => {
    const onChange = vi.fn();
    const { rerender } = render(<PowerSwitch label="Cards" size="small" checked={false} onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Cards" });
    expect(sw.parentElement!.textContent).toBe("Off");
    fireEvent.click(sw);
    expect(onChange).toHaveBeenCalledWith(true);
    rerender(<PowerSwitch label="Cards" size="small" checked onChange={onChange} />);
    expect(sw.parentElement!.textContent).toBe("On");
  });

  it("toggles from the keyboard with Enter, on and back off, and leaves other keys alone", () => {
    const onChange = vi.fn();
    const { rerender } = render(<PowerSwitch label="Cards" size="small" checked={false} onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Cards" });
    expect(fireEvent.keyDown(sw, { key: "Enter" })).toBe(false);
    expect(onChange).toHaveBeenLastCalledWith(true);
    rerender(<PowerSwitch label="Cards" size="small" checked onChange={onChange} />);
    fireEvent.keyDown(sw, { key: "Enter" });
    expect(onChange).toHaveBeenLastCalledWith(false);
    expect(fireEvent.keyDown(sw, { key: "a" })).toBe(true);
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("is disabled: its word and track dimmed, not toggled by a click or Enter", () => {
    const onChange = vi.fn();
    render(<PowerSwitch label="Desktop" size="small" checked={false} disabled onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Desktop" }) as HTMLInputElement;
    expect(sw.disabled).toBe(true);
    expect(track(sw).className).toContain("opacity-40");
    expect(screen.getByText("Off").className).toContain("opacity-40");
    fireEvent.click(sw);
    fireEvent.keyDown(sw, { key: "Enter" });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("is a plain checkbox when asked, which a click toggles and Enter does not", () => {
    const onChange = vi.fn();
    render(<PowerSwitch label="Run stuck" size="large" role="checkbox" checked={false} onChange={onChange} />);
    expect(screen.queryByRole("switch")).toBeNull();
    const box = screen.getByRole("checkbox", { name: "Run stuck" });
    expect(fireEvent.keyDown(box, { key: "Enter" })).toBe(true);
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.click(box);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("draws words before On or Off, all of it the switch, dimmed together when off limits", () => {
    const { rerender } = render(<PowerSwitch label="Nightly" size="small" checked onChange={() => {}}>Schedule </PowerSwitch>);
    const sw = screen.getByRole("switch", { name: "Nightly" });
    expect(sw.parentElement!.textContent).toBe("Schedule On");
    expect(screen.getByText("Schedule").className).not.toContain("opacity-40");
    rerender(<PowerSwitch label="Nightly" size="small" checked={false} disabled onChange={() => {}}>Schedule </PowerSwitch>);
    expect(sw.parentElement!.textContent).toBe("Schedule Off");
    for (const word of ["Schedule", "Off"]) expect(screen.getByText(word).className).toContain("opacity-40");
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
