import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { VimsHost } from "./api";
import { emptyState } from "./fleet";
import { refusalKey, SettingsIntegrations } from "./SettingsIntegrations";
import { settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const vims = (over: Partial<VimsHost> = {}): VimsHost => ({ kind: "vims", owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 8, ...over });

let setHost: (host: VimsHost | undefined) => void = () => {};
function Harness({ start, integration }: { start?: VimsHost; integration?: string }) {
  const [host, set] = useState(start);
  useEffect(() => {
    setHost = set;
  }, []);
  const state = { ...emptyState, synced: true, settings: settings({ ...(host && { host: { vims: host } }) }) };
  return <SettingsIntegrations {...pageProps({ state })} integration={integration} />;
}
/** `integration` null shows the list. */
const show = (start?: VimsHost, integration: string | null = "vims") => renderApp(<Harness start={start} integration={integration ?? undefined} />);
const incoming = (host: VimsHost | undefined) => act(() => setHost(host));

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const row = (label: string) => screen.getAllByLabelText(label).find((el) => el.closest("[data-row]"))!.closest("[data-row]") as HTMLElement;
const save = () => fireEvent.click(screen.getByRole("button", { name: /^Save/ }));

describe("SettingsIntegrations", () => {
  it("lists the integrations with their summaries, each linking to its page", async () => {
    await show(vims({ owners: ["A", "B"], vcpu_limit: 4 }), null);
    const link = screen.getByRole("link", { name: /Vims/ });
    expect(link.getAttribute("href")).toBe("/settings/integrations/vims");
    expect(link.textContent).toContain("A, B · tomkaczocha · 4 vCPU");
  });

  it("says so for an integration that is not listed, with the way back", async () => {
    await show(undefined, "nope");
    expect(screen.getByText("No integration nope")).toBeDefined();
    expect(screen.getByRole("link", { name: "Settings → Integrations" }).getAttribute("href")).toBe("/settings/integrations");
  });

  describe("the Vims page", () => {
    it("shows the defaults while host:vims is unset, and no bar", async () => {
      await show();
      expect((screen.getByLabelText("Owners") as HTMLInputElement).value).toBe("Trilogy-Care");
      expect((screen.getByLabelText("Login") as HTMLInputElement).value).toBe("tomkaczocha");
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("8");
      expect(bar()).toBeNull();
    });

    it("collects edits in the review bar, each as old → new, and a value put back leaves it", async () => {
      await show(vims({ owners: ["A", "B"] }));
      type("Owners", "A,  B");
      expect(bar()).toBeNull();
      type("Owners", "A, B, C");
      type("vCPU limit", "12");
      const region = bar()!;
      expect(region.textContent).toContain("2 changes");
      expect(within(region).getByLabelText("Vims owners").textContent).toContain("A, B → A, B, C");
      expect(within(region).getByLabelText("Vims vCPU limit").textContent).toContain("8 → 12");
      type("vCPU limit", "8");
      expect(bar()!.textContent).toContain("1 change");
    });

    it("sends the whole of host:vims, owners trimmed with blanks dropped", async () => {
      const calls = mockFetch(json(200, { settings: vims({ owners: ["A", "B"], login: "bot", vcpu_limit: 4 }) }));
      await show();
      type("Owners", " A , ,B ,");
      type("Login", " bot ");
      type("vCPU limit", "4");
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls).toEqual([{ url: "/api/factory/hosts/vims", method: "POST", body: { owners: ["A", "B"], login: "bot", vcpu_limit: 4 } }]);
      expect((screen.getByLabelText("Owners") as HTMLInputElement).value).toBe("A, B");
    });

    it("sends the unedited fields too", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 16 }) }));
      await show();
      type("vCPU limit", "16");
      save();
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(calls[0].body).toEqual({ owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 16 });
    });

    it("sends nothing for a vCPU limit that is not a whole number", async () => {
      const calls = mockFetch();
      await show();
      type("vCPU limit", "many");
      save();
      expect(await screen.findByText(/vCPU limit must be a whole number, 1 or more/)).toBeDefined();
      expect(calls).toHaveLength(0);
    });

    it.each(["0", "-1", "1.5", "5000000000"])("sends nothing for a vCPU limit of %s, and says so on the vCPU row", async (text) => {
      const calls = mockFetch();
      await show();
      type("vCPU limit", text);
      save();
      expect(await within(row("vCPU limit")).findByText(/must be a whole number, 1 or more/)).toBeDefined();
      expect(calls).toHaveLength(0);
    });

    it("puts the route's shape sentence beside the vCPU field", () => {
      // The sentence `read_fields` in crates/foundryd/src/api/factory.rs sends for this route, word for word.
      expect(refusalKey("the body must be exactly a JSON object of owners, login and vcpu_limit, each of the type it has")).toBe("vcpu_limit");
    });

    it("sends a vCPU limit of 1", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 1 }) }));
      await show();
      type("vCPU limit", "1");
      save();
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(calls[0].body).toMatchObject({ vcpu_limit: 1 });
    });

    it("shows the daemon's refusal of the vCPU limit beside the vCPU field", async () => {
      mockFetch(json(422, { error: "the vCPU limit of host:vims is at least 1" }));
      await show();
      type("vCPU limit", "3");
      save();
      await waitFor(() => expect(within(row("vCPU limit")).getByText(/vCPU limit of host:vims is at least 1/)).toBeDefined());
      expect(within(row("Owners")).queryByRole("alert")).toBeNull();
      expect(within(row("Login")).queryByRole("alert")).toBeNull();
    });

    it("shows a refusal that names owners under owners, one that names login under login, and any other beside the bar", async () => {
      mockFetch(
        json(409, { error: "cannot take an owner out of host:vims.owners while a project of that owner has vims on" }),
        json(422, { error: "host:vims.login must not be blank" }),
        json(409, { error: "something else" }),
      );
      await show();
      type("Owners", "Other");
      save();
      await waitFor(() => expect(within(row("Owners")).getByText(/owner out of host:vims.owners/)).toBeDefined());
      expect(within(row("Login")).queryByRole("alert")).toBeNull();
      save();
      await waitFor(() => expect(within(row("Login")).getByText(/login must not be blank/)).toBeDefined());
      type("Owners", "Other2");
      save();
      await waitFor(() => expect(screen.getAllByText("something else").length).toBeGreaterThan(0));
      expect(within(row("Owners")).queryByText("something else")).toBeNull();
      expect(within(row("Login")).queryByText("something else")).toBeNull();
      expect(bar()).not.toBeNull();
    });

    it("marks an edited field that changed elsewhere, and asks for a look before it saves", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 12, login: "other" }) }));
      await show();
      type("vCPU limit", "12");
      await incoming(vims({ vcpu_limit: 10 }));
      expect(row("vCPU limit").getAttribute("data-stale")).toBe("true");
      expect(row("vCPU limit").textContent).toContain("This changed elsewhere, to 10, since you edited it.");
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("12");
      fireEvent.click(screen.getByRole("button", { name: "Look again" }));
      expect(calls).toHaveLength(0);
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
    });

    it("lets a field not being edited follow an incoming change", async () => {
      await show();
      type("vCPU limit", "12");
      await incoming(vims({ login: "other" }));
      expect((screen.getByLabelText("Login") as HTMLInputElement).value).toBe("other");
      expect(row("Login").getAttribute("data-stale")).toBeNull();
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("12");
    });
  });
});
