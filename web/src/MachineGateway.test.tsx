import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { MachineGateway } from "./MachineGateway";
import { ME, OTHER } from "./test-fixtures";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const w4: MachineView = { id: OTHER, name: "foundry-w4", listed: true, status: "online", sample: null, workspaces: [] };

const held = (url: NonNullable<NonNullable<MachineHeld["gateway"]>["url"]> = "none"): MachineHeld => ({
  logins: [],
  skill: true,
  default: null,
  gateway: { key: true, management: false, ...(url === "none" ? {} : { url }) },
  vims: null,
});

const NEW = { machine_settings: true, hosts: true, start_choices: true };
const OLD = { machine_settings: true, hosts: true };

const WARNING = "A gateway is for upstreams you are permitted to call. Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions. Foundry does not check what is behind it.";
const NOTE = "While the gateway is on, this machine's sessions use it and the AI accounts list does not apply here. Model and effort defaults still do.";

function show(over: { held?: MachineHeld; capabilities?: Record<string, Capabilities>; here?: string } = {}) {
  return renderApp(<MachineGateway machine={w4} held={"held" in over ? over.held : held("none")} capabilities={over.capabilities ?? { [OTHER]: NEW }} here={over.here ?? OTHER} />);
}

const section = () => screen.getByTestId("model-gateway-section");
const option = (name: string) => within(section()).getByRole("radio", { name });
const urlRow = () => screen.getByRole("group", { name: "Gateway URL" });

describe("MachineGateway", () => {
  it("shows the reference's heading, sub line, switch, rows, warning and note", async () => {
    await show({ held: held("stored") });
    const box = section();
    expect(within(box).getByRole("heading", { level: 3 }).textContent).toBe("Model gateway");
    expect(box.textContent).toContain("Off by default. Sessions on foundry-w4 sign in with the AI accounts list.");
    expect(within(box).getByRole("radiogroup", { name: "Route this machine's Claude sessions through a gateway" })).toBeTruthy();
    expect(box.textContent).toContain("Route this machine's Claude sessions through a gateway");
    expect(option("Off · default")).toBeTruthy();
    expect(option("On · shown below")).toBeTruthy();
    expect(box.textContent).toContain("Gateway key: under Kept on this machine.");
    expect(within(box).getByText(WARNING)).toBeTruthy();
    expect(within(box).getByText(NOTE)).toBeTruthy();
  });

  it("with a stored URL shows the switch on, the URL as Set and offers Replace", async () => {
    await show({ held: held("stored") });
    expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    expect(option("Off · default").getAttribute("aria-checked")).toBe("false");
    expect(within(urlRow()).getByText("Set")).toBeTruthy();
    expect(within(urlRow()).getByRole("button", { name: "Replace" })).toBeTruthy();
  });

  it("with no URL shows the switch off, the URL as Not set and offers Set", async () => {
    await show({ held: held("none") });
    expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
    expect(option("On · shown below").getAttribute("aria-checked")).toBe("false");
    expect(within(urlRow()).getByText("Not set")).toBeTruthy();
    expect(within(urlRow()).getByRole("button", { name: "Set" })).toBeTruthy();
  });

  describe("a machine whose gateway is unknown", () => {
    for (const [what, over] of [
      ["is a peer too old to send its URL source", { held: held(), capabilities: { [OTHER]: OLD }, here: ME }],
      ["is a peer that sends no URL source and answers start choices, as v0.50 to v0.59 do with a URL set at install", { held: held(), capabilities: { [OTHER]: NEW }, here: ME }],
      ["reports no gateway", { held: { ...held(), gateway: null } }],
      ["has sent no held record yet", { held: undefined }],
    ] as const)
      it(`checks neither option and locks the switch and the URL row when it ${what}`, async () => {
        const calls = mockFetch(json(200, {}));
        await show(over);
        for (const name of ["Off · default", "On · shown below"]) {
          expect(option(name).getAttribute("aria-checked")).toBe("false");
          expect((option(name) as HTMLButtonElement).disabled).toBe(true);
        }
        expect(within(urlRow()).getByText("unknown")).toBeTruthy();
        expect(within(urlRow()).queryByRole("button")).toBeNull();
        expect(within(section()).getByText("foundry-w4 does not report its gateway yet, so it cannot be changed here.")).toBeTruthy();
        fireEvent.click(option("On · shown below"));
        fireEvent.click(option("Off · default"));
        expect(screen.queryByLabelText("New gateway URL")).toBeNull();
        await new Promise((done) => setTimeout(done, 0));
        expect(calls).toEqual([]);
      });

    it("reads a gateway with no URL source from this machine as no URL, since the daemon leaves none off the wire", async () => {
      await renderApp(<MachineGateway machine={{ ...w4, id: ME }} held={held()} capabilities={{}} here={ME} />);
      expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
      expect((option("On · shown below") as HTMLButtonElement).disabled).toBe(false);
      expect(within(urlRow()).getByText("Not set")).toBeTruthy();
      expect(within(urlRow()).getByRole("button", { name: "Set" })).toBeTruthy();
      expect(within(section()).queryByText(/does not report its gateway/)).toBeNull();
    });

    it("says nothing about an unknown gateway on a machine that reports one", async () => {
      await show({ held: held("none") });
      expect(within(section()).queryByText(/does not report its gateway/)).toBeNull();
    });
  });

  it("with the URL set at install shows the switch on and disabled, with the install title", async () => {
    await show({ held: held("install") });
    const group = within(section()).getByRole("radiogroup", { name: "Route this machine's Claude sessions through a gateway" });
    expect(group.getAttribute("title")).toBe("Set at install (FOUNDRY_GATEWAY_URL)");
    expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    expect((option("On · shown below") as HTMLButtonElement).disabled).toBe(true);
    expect((option("Off · default") as HTMLButtonElement).disabled).toBe(true);
    expect(within(urlRow()).getByText("Set")).toBeTruthy();
    expect(within(urlRow()).queryByRole("button")).toBeNull();
    expect(within(section()).getByText("Set at install (FOUNDRY_GATEWAY_URL), so it cannot be changed here.")).toBeTruthy();
  });

  it("says nothing about an install URL on a machine without one", async () => {
    await show({ held: held("stored") });
    expect(within(section()).queryByText(/Set at install/)).toBeNull();
  });

  it("turning the switch on asks for the URL and stores it as gateway-url", async () => {
    const calls = mockFetch(json(200, {}));
    await show({ held: held("none") });
    expect(screen.queryByLabelText("New gateway URL")).toBeNull();
    fireEvent.click(option("On · shown below"));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://gateway.example/v1" } });
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "gateway-url", value: "https://gateway.example/v1" } }]));
    await waitFor(() => expect(screen.queryByLabelText("New gateway URL")).toBeNull());
  });

  it("Set on the URL row asks for the URL the same way", async () => {
    const calls = mockFetch(json(200, {}));
    await show({ held: held("none") });
    fireEvent.click(within(urlRow()).getByRole("button", { name: "Set" }));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "http://10.0.0.2:8317" } });
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "gateway-url", value: "http://10.0.0.2:8317" } }]));
  });

  it("Replace stores a new URL", async () => {
    const calls = mockFetch(json(200, {}));
    await show({ held: held("stored") });
    fireEvent.click(within(urlRow()).getByRole("button", { name: "Replace" }));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://other.example" } });
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "gateway-url", value: "https://other.example" } }]));
  });

  it("Cancel drops the typed URL and sends nothing", async () => {
    const calls = mockFetch();
    await show({ held: held("none") });
    fireEvent.click(option("On · shown below"));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://typed.example" } });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByLabelText("New gateway URL")).toBeNull();
    expect(calls).toEqual([]);
  });

  it("turning the switch off clears gateway-url", async () => {
    const calls = mockFetch(json(200, {}));
    await show({ held: held("stored") });
    fireEvent.click(option("Off · default"));
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets/clear`, method: "POST", body: { name: "gateway-url" } }]));
  });

  it("shows a refused store and keeps the URL out of the page", async () => {
    mockFetch(json(400, { error: "a gateway-url value is an http or https URL on one line" }));
    await show({ held: held("none") });
    fireEvent.click(option("On · shown below"));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "ftp://nope" } });
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    expect((await screen.findByRole("alert")).textContent).toBe("a gateway-url value is an http or https URL on one line");
    expect(section().innerHTML).not.toContain("ftp://nope");
  });

  it("drops the typed URL once it is sent, so the editor opens empty again", async () => {
    mockFetch(json(400, { error: "a gateway-url value is an http or https URL on one line" }));
    await show({ held: held("none") });
    fireEvent.click(option("On · shown below"));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://secret-host.example" } });
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    await screen.findByRole("alert");
    fireEvent.click(within(urlRow()).getByRole("button", { name: "Set" }));
    expect((screen.getByLabelText("New gateway URL") as HTMLInputElement).value).toBe("");
  });

  it("Off while the switch is already off sends nothing and closes the editor", async () => {
    const calls = mockFetch(json(200, {}));
    await show({ held: held("none") });
    fireEvent.click(option("On · shown below"));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://typed.example" } });
    fireEvent.click(option("Off · default"));
    expect(screen.queryByLabelText("New gateway URL")).toBeNull();
    await new Promise((done) => setTimeout(done, 0));
    expect(calls).toEqual([]);
  });

  it("On while the switch is already on opens nothing", async () => {
    await show({ held: held("stored") });
    fireEvent.click(option("On · shown below"));
    expect(screen.queryByLabelText("New gateway URL")).toBeNull();
  });

  it("closes the editor and drops the typed URL when the machine goes offline", async () => {
    const online = { [OTHER]: NEW };
    function Harness() {
      const [capabilities, setCapabilities] = useState<Record<string, Capabilities>>(online);
      return (
        <>
          <button type="button" onClick={() => setCapabilities(capabilities === online ? {} : online)}>
            flip
          </button>
          <MachineGateway machine={w4} held={held("stored")} capabilities={capabilities} here={ME} />
        </>
      );
    }
    await renderApp(<Harness />);
    fireEvent.click(within(urlRow()).getByRole("button", { name: "Replace" }));
    fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://typed.example" } });
    fireEvent.click(screen.getByRole("button", { name: "flip" }));
    expect(screen.queryByLabelText("New gateway URL")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "flip" }));
    fireEvent.click(within(urlRow()).getByRole("button", { name: "Replace" }));
    expect((screen.getByLabelText("New gateway URL") as HTMLInputElement).value).toBe("");
  });

  it("locks the switch and the URL row while the machine is offline", async () => {
    await show({ held: held("stored"), capabilities: {}, here: ME });
    expect((option("On · shown below") as HTMLButtonElement).disabled).toBe(true);
    expect((option("Off · default") as HTMLButtonElement).disabled).toBe(true);
    expect(within(urlRow()).queryByRole("button")).toBeNull();
  });

  describe("what a clear or a store answers", () => {
    const UNCONFIRMED = "Save could not be confirmed. Check foundry-w4's page once it reports again.";
    const CLEAR_UNCONFIRMED = "Clear could not be confirmed. Check foundry-w4's page once it reports again.";

    async function storeOn(url = "https://gateway.example/v1") {
      fireEvent.click(option("On · shown below"));
      fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: url } });
      fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    }

    it("a cleared URL says so in a status line", async () => {
      mockFetch(json(200, {}));
      await show({ held: held("stored") });
      fireEvent.click(option("Off · default"));
      const line = await screen.findByRole("status");
      expect(line.textContent).toBe("Gateway URL cleared.");
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("a refused clear shows the server's reason as an alert and keeps the switch on", async () => {
      mockFetch(json(400, { error: "gateway-url is not a secret this machine keeps" }));
      await show({ held: held("stored") });
      fireEvent.click(option("Off · default"));
      expect((await screen.findByRole("alert")).textContent).toBe("gateway-url is not a secret this machine keeps");
      expect(screen.queryByRole("status")).toBeNull();
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    });

    it("an unconfirmed clear says it could not be confirmed and keeps the switch on", async () => {
      mockFetch(json(504, { error: "link dropped" }));
      await show({ held: held("stored") });
      fireEvent.click(option("Off · default"));
      const line = await screen.findByRole("alert");
      expect(line.textContent).toBe(CLEAR_UNCONFIRMED);
      expect(line.className).toContain("text-(--set-warn)");
      expect(screen.queryByText("Gateway URL cleared.")).toBeNull();
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    });

    it("a clear whose request throws says the clear could not be confirmed and keeps the switch on", async () => {
      vi.stubGlobal("fetch", vi.fn(() => Promise.reject(new TypeError("Failed to fetch"))));
      await show({ held: held("stored") });
      fireEvent.click(option("Off · default"));
      const line = await screen.findByRole("alert");
      expect(line.textContent).toBe(CLEAR_UNCONFIRMED);
      expect(line.className).toContain("text-(--set-warn)");
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    });

    it("a stored URL says so in a status line", async () => {
      mockFetch(json(200, {}));
      await show({ held: held("none") });
      await storeOn();
      expect((await screen.findByRole("status")).textContent).toBe("Gateway URL stored. Sessions started from now on use it.");
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("an unconfirmed store says it could not be confirmed and leaves the switch off", async () => {
      mockFetch(json(504, { error: "link dropped" }));
      await show({ held: held("none") });
      await storeOn();
      const line = await screen.findByRole("alert");
      expect(line.textContent).toBe(UNCONFIRMED);
      expect(line.className).toContain("text-(--set-warn)");
      expect(screen.queryByRole("status")).toBeNull();
      expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
    });
  });

  describe("the switch before the machine reports again", () => {
    async function storeOn() {
      fireEvent.click(option("On · shown below"));
      fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://gateway.example/v1" } });
      fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
      await screen.findByRole("status");
    }

    it("shows a URL just stored as on, Set and Replace", async () => {
      mockFetch(json(200, {}));
      await show({ held: held("none") });
      await storeOn();
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
      expect(option("Off · default").getAttribute("aria-checked")).toBe("false");
      expect(within(urlRow()).getByText("Set")).toBeTruthy();
      expect(within(urlRow()).getByRole("button", { name: "Replace" })).toBeTruthy();
      fireEvent.click(option("On · shown below"));
      expect(screen.queryByLabelText("New gateway URL")).toBeNull();
    });

    it("Off right after a store clears the URL it stored", async () => {
      const calls = mockFetch(json(200, {}), json(200, {}));
      await show({ held: held("none") });
      await storeOn();
      fireEvent.click(option("Off · default"));
      await waitFor(() => expect(calls.at(-1)).toEqual({ url: `/api/machines/${OTHER}/secrets/clear`, method: "POST", body: { name: "gateway-url" } }));
      await waitFor(() => expect(option("Off · default").getAttribute("aria-checked")).toBe("true"));
      expect(within(urlRow()).getByText("Not set")).toBeTruthy();
    });

    it("On right after a clear asks for a URL again", async () => {
      mockFetch(json(200, {}));
      await show({ held: held("stored") });
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
      fireEvent.click(option("On · shown below"));
      expect(screen.getByLabelText("New gateway URL")).toBeTruthy();
    });

    it("follows the machine once it reports a different URL source", async () => {
      mockFetch(json(200, {}));
      function Harness() {
        const [url, setUrl] = useState<"none" | "stored">("none");
        return (
          <>
            <button type="button" onClick={() => setUrl(url === "none" ? "stored" : "none")}>
              report
            </button>
            <MachineGateway machine={w4} held={held(url)} capabilities={{ [OTHER]: NEW }} here={OTHER} />
          </>
        );
      }
      await renderApp(<Harness />);
      await storeOn();
      fireEvent.click(screen.getByRole("button", { name: "report" }));
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
      fireEvent.click(screen.getByRole("button", { name: "report" }));
      expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
      expect(within(urlRow()).getByText("Not set")).toBeTruthy();
    });
  });

  describe("a status line the machine's report has overtaken", () => {
    function Harness({ first }: { first: MachineHeld }) {
      const [record, setRecord] = useState<MachineHeld | undefined>(first);
      return (
        <>
          <button type="button" onClick={() => setRecord(held("stored"))}>
            report stored
          </button>
          <button type="button" onClick={() => setRecord(held())}>
            report none
          </button>
          <button type="button" onClick={() => setRecord(held("install"))}>
            report install
          </button>
          <button type="button" onClick={() => setRecord(undefined)}>
            report nothing
          </button>
          <MachineGateway machine={w4} held={record} capabilities={{ [OTHER]: NEW }} here={OTHER} />
        </>
      );
    }

    it("keeps Gateway URL cleared while the machine reports no URL", async () => {
      mockFetch(json(200, {}));
      await renderApp(<Harness first={held("stored")} />);
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      fireEvent.click(screen.getByRole("button", { name: "report none" }));
      expect(screen.getByRole("status").textContent).toBe("Gateway URL cleared.");
    });

    it("drops Gateway URL cleared once the machine reports a URL again", async () => {
      mockFetch(json(200, {}));
      await renderApp(<Harness first={held("stored")} />);
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      fireEvent.click(screen.getByRole("button", { name: "report stored" }));
      expect(screen.queryByText("Gateway URL cleared.")).toBeNull();
    });

    it("drops Gateway URL cleared once the machine reports a URL set at install", async () => {
      mockFetch(json(200, {}));
      await renderApp(<Harness first={held("stored")} />);
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      fireEvent.click(screen.getByRole("button", { name: "report install" }));
      expect(screen.queryByText("Gateway URL cleared.")).toBeNull();
    });

    it("drops Gateway URL cleared once the gateway is unknown", async () => {
      mockFetch(json(200, {}));
      await renderApp(<Harness first={held("stored")} />);
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      fireEvent.click(screen.getByRole("button", { name: "report nothing" }));
      expect(screen.queryByText("Gateway URL cleared.")).toBeNull();
    });

    it("drops Gateway URL stored once the machine reports no URL", async () => {
      mockFetch(json(200, {}));
      await renderApp(<Harness first={held()} />);
      fireEvent.click(option("On · shown below"));
      fireEvent.change(screen.getByLabelText("New gateway URL"), { target: { value: "https://gateway.example/v1" } });
      fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
      await screen.findByRole("status");
      fireEvent.click(screen.getByRole("button", { name: "report none" }));
      expect(screen.queryByText(/Gateway URL stored/)).toBeNull();
    });
  });

  describe("a report that repeats the URL source", () => {
    it("drops the remembered clear when the machine reports stored again, and Off clears again", async () => {
      const calls = mockFetch(json(200, {}), json(200, {}));
      function Harness() {
        const [record, setRecord] = useState(() => held("stored"));
        return (
          <>
            <button type="button" onClick={() => setRecord(held("stored"))}>
              report
            </button>
            <MachineGateway machine={w4} held={record} capabilities={{ [OTHER]: NEW }} here={OTHER} />
          </>
        );
      }
      await renderApp(<Harness />);
      fireEvent.click(option("Off · default"));
      await screen.findByRole("status");
      expect(option("Off · default").getAttribute("aria-checked")).toBe("true");
      fireEvent.click(screen.getByRole("button", { name: "report" }));
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
      expect(within(urlRow()).getByText("Set")).toBeTruthy();
      fireEvent.click(option("Off · default"));
      await waitFor(() => expect(calls).toHaveLength(2));
      expect(calls[1]).toEqual({ url: `/api/machines/${OTHER}/secrets/clear`, method: "POST", body: { name: "gateway-url" } });
    });
  });

  describe("the switch from the keyboard", () => {
    it("is one Tab stop, on the checked option", async () => {
      await show({ held: held("stored") });
      expect(option("On · shown below").tabIndex).toBe(0);
      expect(option("Off · default").tabIndex).toBe(-1);
    });

    it("moves focus with the arrow keys without picking, so arrowing onto Off clears nothing", async () => {
      const calls = mockFetch(json(200, {}));
      await show({ held: held("stored") });
      option("On · shown below").focus();
      fireEvent.keyDown(option("On · shown below"), { key: "ArrowLeft" });
      expect(document.activeElement).toBe(option("Off · default"));
      fireEvent.keyDown(option("Off · default"), { key: "ArrowRight" });
      expect(document.activeElement).toBe(option("On · shown below"));
      await new Promise((done) => setTimeout(done, 0));
      expect(calls).toEqual([]);
      expect(option("On · shown below").getAttribute("aria-checked")).toBe("true");
    });
  });

  it("gives the switch and the URL row's button a disabled look", async () => {
    await show({ held: held("none") });
    for (const control of [option("Off · default"), option("On · shown below"), within(urlRow()).getByRole("button", { name: "Set" })]) {
      expect(control.className).toContain("disabled:cursor-not-allowed");
      expect(control.className).toContain("disabled:opacity-50");
    }
  });
});
