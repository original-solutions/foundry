import { act, fireEvent, screen } from "@testing-library/react";
import { useEffect, useState } from "react";
import { describe, expect, it, vi } from "vitest";
import type { Change, Refusal } from "./reviewDiff";
import { ReviewBar } from "./ReviewBar";
import type { Access } from "./settingAccess";
import { renderApp } from "./test-utils";

const runs: Change = { key: "max_runs", label: "Runs at once", before: "3", after: "4" };
const paused: Change = { key: "paused", label: "Pause claims", before: "off", after: "on" };

const bar = (props: Partial<Parameters<typeof ReviewBar>[0]> = {}) =>
  renderApp(<ReviewBar changes={[runs, paused]} onSave={async () => []} onDiscard={() => {}} stale={[]} {...props} />);

describe("ReviewBar", () => {
  it("is hidden with no changes", async () => {
    await bar({ changes: [] });
    expect(screen.queryByRole("button", { name: /Save/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });

  it("lists each change as old to new, with the count on Save", async () => {
    await bar();
    const region = await screen.findByRole("region", { name: "Unsaved changes" });
    expect(region.textContent).toContain("2 changes");
    expect(region.textContent).toContain("Runs at once 3 → 4");
    expect(region.textContent).toContain("Pause claims off → on");
    expect(screen.getByRole("button", { name: "Save 2 changes" })).toBeDefined();
  });

  it("says one change in the singular", async () => {
    await bar({ changes: [runs] });
    expect((await screen.findByRole("region", { name: "Unsaved changes" })).textContent).toContain("1 change ·");
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("calls onDiscard from Discard", async () => {
    const onDiscard = vi.fn();
    await bar({ onDiscard });
    fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
    expect(onDiscard).toHaveBeenCalledTimes(1);
  });

  it("shows a refusal that names a key beside that change, and one with no key beside Save", async () => {
    const onSave = vi.fn(async () => [{ key: "max_runs", message: "Too many" }, { message: "The daemon said no" }]);
    await bar({ onSave });
    fireEvent.click(await screen.findByRole("button", { name: "Save 2 changes" }));
    const note = await screen.findByText("The daemon said no");
    const row = screen.getByRole("listitem", { name: "Runs at once" });
    expect(row.textContent).toContain("Too many");
    const other = screen.getByRole("listitem", { name: "Pause claims" });
    expect(other.textContent).not.toContain("Too many");
    expect(note.closest("[data-beside]")?.getAttribute("data-beside")).toBe("save");
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  it("keeps a refusal while the rest of the save lands in the same step, and drops it when a change is edited after", async () => {
    function Half() {
      const [changes, setChanges] = useState([runs, paused]);
      const onSave = async () => {
        setChanges([runs]);
        return [{ key: "max_runs", message: "Too many" }, { message: "The daemon said no" }];
      };
      return (
        <>
          <button onClick={() => setChanges([{ ...runs, after: "5" }])}>Edit</button>
          <ReviewBar changes={changes} onSave={onSave} onDiscard={() => {}} stale={[]} />
        </>
      );
    }
    await renderApp(<Half />);
    fireEvent.click(await screen.findByRole("button", { name: "Save 2 changes" }));
    expect(await screen.findByRole("button", { name: "Save 1 change" })).toBeDefined();
    expect(await screen.findByText("The daemon said no")).toBeDefined();
    expect(screen.getByRole("listitem", { name: "Runs at once" }).textContent).toContain("Too many");
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByText("The daemon said no")).toBeNull();
    expect(screen.queryByText("Too many")).toBeNull();
  });

  it("marks a stale row, and asks for a fresh look before it calls onSave", async () => {
    const onSave = vi.fn(async () => []);
    await bar({ onSave, stale: ["max_runs"] });
    const row = await screen.findByRole("listitem", { name: "Runs at once" });
    expect(row.textContent).toContain("changed elsewhere");
    expect(screen.getByRole("listitem", { name: "Pause claims" }).textContent).not.toContain("changed elsewhere");

    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(onSave).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" })));
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  it("shows a refusal keyed to a field with no change beside Save", async () => {
    const onSave = vi.fn(async () => [{ key: "model", message: "no such model" }]);
    await bar({ onSave, changes: [runs] });
    fireEvent.click(await screen.findByRole("button", { name: "Save 1 change" }));
    const note = await screen.findByText("no such model");
    expect(note.closest("[data-beside]")?.getAttribute("data-beside")).toBe("save");
  });

  it("tells onLook when Look again is pressed, and sends nothing", async () => {
    const onLook = vi.fn();
    const onSave = vi.fn(async () => []);
    await bar({ onSave, onLook, stale: ["max_runs"] });
    fireEvent.click(await screen.findByRole("button", { name: "Look again" }));
    expect(onLook).toHaveBeenCalledTimes(1);
    expect(onSave).not.toHaveBeenCalled();
  });

  it("asks for a fresh look again when a field goes stale again, or a different one does", async () => {
    let set: (stale: string[]) => void = () => {};
    function Harness() {
      const [stale, setStale] = useState<string[]>(["max_runs"]);
      set = setStale;
      return <ReviewBar changes={[runs, paused]} onSave={async () => []} onDiscard={() => {}} stale={stale} />;
    }
    await renderApp(<Harness />);
    fireEvent.click(await screen.findByRole("button", { name: "Look again" }));
    expect(screen.getByRole("button", { name: "Save 2 changes" })).toBeDefined();

    act(() => set([]));
    expect(screen.getByRole("button", { name: "Save 2 changes" })).toBeDefined();
    act(() => set(["max_runs"]));
    expect(screen.getByRole("button", { name: "Look again" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));

    act(() => set(["max_runs", "paused"]));
    expect(screen.getByRole("button", { name: "Look again" })).toBeDefined();
  });

  it("calls onSave once when Save is pressed again while it is still pending", async () => {
    let finish: (r: Refusal[]) => void = () => {};
    const onSave = vi.fn(() => new Promise<Refusal[]>((resolve) => (finish = resolve)));
    await bar({ onSave });
    const save = await screen.findByRole("button", { name: "Save 2 changes" });
    fireEvent.click(save);
    fireEvent.click(save);
    expect(onSave).toHaveBeenCalledTimes(1);
    await act(async () => finish([]));
  });

  it("writes an empty value as the word empty, on either side of the arrow", async () => {
    await bar({ changes: [{ key: "effort", label: "Effort", before: "high", after: "" }, { key: "login", label: "Login", before: "", after: "octo" }] });
    const region = await screen.findByRole("region", { name: "Unsaved changes" });
    expect(region.textContent).toContain("Effort high → empty");
    expect(region.textContent).toContain("Login empty → octo");
  });

  describe("access", () => {
    const locked: Access = { editable: false, reason: "The coordinator is too old" };
    const submit = () => screen.getByRole("button", { name: "Save 2 changes" }) as HTMLButtonElement;

    it("says why beside a Save that sends nothing while the settings are locked, and leaves Discard open", async () => {
      const onSave = vi.fn(async () => []);
      const onDiscard = vi.fn();
      await bar({ access: locked, onSave, onDiscard });
      const why = await screen.findByText("The coordinator is too old");
      expect(why.closest("[data-beside]")?.getAttribute("data-beside")).toBe("save");
      expect(submit().disabled).toBe(true);
      expect(submit().getAttribute("aria-describedby")).toBe(why.id);
      await act(async () => fireEvent.click(submit()));
      expect(onSave).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(onDiscard).toHaveBeenCalledTimes(1);
    });

    it("saves as before while the settings are editable", async () => {
      const onSave = vi.fn(async () => []);
      await bar({ access: { editable: true }, onSave });
      expect((await screen.findByRole("region", { name: "Unsaved changes" })).querySelector("[data-beside] p")).toBeNull();
      expect(submit().hasAttribute("aria-describedby")).toBe(false);
      await act(async () => fireEvent.click(submit()));
      expect(onSave).toHaveBeenCalledTimes(1);
    });

    it("takes a fresh look at a stale row while locked, then still does not save", async () => {
      const onLook = vi.fn();
      const onSave = vi.fn(async () => []);
      await bar({ access: locked, onLook, onSave, stale: ["max_runs"] });
      fireEvent.click(await screen.findByRole("button", { name: "Look again" }));
      expect(onLook).toHaveBeenCalledTimes(1);
      expect(submit().disabled).toBe(true);
      await act(async () => fireEvent.click(submit()));
      expect(onSave).not.toHaveBeenCalled();
    });

    it.each([
      { to: "Save", when: "an open", during: { editable: true } as Access, name: "Save 2 changes" },
      { to: "Discard", when: "a locked", during: locked, name: "Discard" },
    ])("gives the focus dropped by a refused save to $to when it comes back to $when bar", async ({ during, name }) => {
      let finish: (r: Refusal[]) => void = () => {};
      let turn: () => void = () => {};
      function Locking() {
        const [access, setAccess] = useState<Access>({ editable: true });
        useEffect(() => {
          turn = () => setAccess(during);
        }, []);
        return <ReviewBar changes={[runs, paused]} onSave={() => new Promise((resolve) => (finish = resolve))} onDiscard={() => {}} stale={[]} access={access} />;
      }
      await renderApp(<Locking />);
      await screen.findByRole("region", { name: "Unsaved changes" });
      submit().focus();
      fireEvent.click(submit());
      act(() => turn());
      submit().blur();
      expect(document.activeElement).toBe(document.body);
      await act(async () => finish([{ key: "max_runs", message: "Too many" }]));
      expect(submit().disabled).toBe(!during.editable);
      expect(document.activeElement).toBe(screen.getByRole("button", { name }));
    });
  });

  function Held({ refuse = false }: { refuse?: boolean }) {
    const [changes, setChanges] = useState<Change[]>([runs]);
    const save = async (): Promise<Refusal[]> => {
      if (refuse) return [{ key: "max_runs", message: "Too many" }];
      setChanges([]);
      return [];
    };
    return <ReviewBar changes={changes} onSave={save} onDiscard={() => setChanges([])} stale={[]} />;
  }

  it("says the changes were saved and holds the focus there once the bar leaves, so the keyboard is not dropped on the page", async () => {
    await renderApp(<Held />);
    const save = await screen.findByRole("button", { name: "Save 1 change" });
    save.focus();
    await act(async () => fireEvent.click(save));
    const said = await screen.findByRole("status");
    expect(said.textContent).toBe("Changes saved.");
    expect(document.activeElement).toBe(said);
  });

  it("says the changes were discarded and holds the focus there", async () => {
    await renderApp(<Held />);
    const discard = await screen.findByRole("button", { name: "Discard" });
    discard.focus();
    await act(async () => fireEvent.click(discard));
    const said = await screen.findByRole("status");
    expect(said.textContent).toBe("Changes discarded.");
    expect(document.activeElement).toBe(said);
  });

  it("gives the focus back to Save after a refused save", async () => {
    await renderApp(<Held refuse />);
    const save = await screen.findByRole("button", { name: "Save 1 change" });
    save.focus();
    await act(async () => fireEvent.click(save));
    await screen.findByText("Too many");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Save 1 change" }));
  });
});
