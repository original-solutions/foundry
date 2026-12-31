import { afterEach, describe, expect, it, vi } from "vitest";
import { gatewayKeys, land, projectSpot, readProject, readProjectPart, readSpot, readStatusSpot } from "./landing";

const scrollIntoView = Element.prototype.scrollIntoView;

afterEach(() => {
  document.body.innerHTML = "";
  Element.prototype.scrollIntoView = scrollIntoView;
});

describe("readSpot", () => {
  it("reads a GitHub login, with or without the leading #", () => {
    expect(readSpot("github:billing-bot")).toEqual({ mark: "github", kept: true, login: "billing-bot" });
    expect(readSpot("#github:sam_bot")).toEqual({ mark: "github", kept: true, login: "sam_bot" });
  });

  it("reads the keys and each integration's token as kept on the machine", () => {
    expect(gatewayKeys).toEqual({ key: "gateway", management: "gateway-management" });
    expect(readSpot(gatewayKeys.key)).toEqual({ mark: "gateway", kept: true });
    expect(readSpot(gatewayKeys.management)).toEqual({ mark: "gateway-management", kept: true });
    expect(readSpot("vims")).toEqual({ mark: "vims", kept: true });
  });

  it("reads the limits and the update as shared", () => {
    expect(readSpot("max_sessions")).toEqual({ mark: "max_sessions", kept: false });
    expect(readSpot("max_load_per_core")).toEqual({ mark: "max_load_per_core", kept: false });
    expect(readSpot("min_free_disk_gb")).toEqual({ mark: "min_free_disk_gb", kept: false });
    expect(readSpot("update")).toEqual({ mark: "update", kept: false });
  });

  it("reads nothing from an empty, unknown or loginless hash", () => {
    expect(readSpot("")).toBeUndefined();
    expect(readSpot("name")).toBeUndefined();
    expect(readSpot("github:")).toBeUndefined();
  });
});

describe("a project's spot with a part", () => {
  const queue = projectSpot("p2", "merge-queue");

  it("selects the project whatever part it names", () => {
    expect(queue).toBe("project:p2/merge-queue");
    expect(readProject(`#${queue}`)).toEqual({ mark: projectSpot("p2"), kept: false });
    expect(readProject("project:p2")).toEqual({ mark: "project:p2", kept: false });
    expect(readStatusSpot(queue)).toEqual({ mark: "project:p2", kept: false });
    expect(readProject("project:/merge-queue")).toBeUndefined();
  });

  it("reads the part only where one is named", () => {
    expect(readProjectPart(`#${queue}`)).toEqual({ mark: queue, kept: false });
    expect(readProjectPart(queue)).toEqual({ mark: queue, kept: false });
    for (const hash of ["", "project:p2", "project:p2/", "project:/merge-queue", "github:a/b"]) expect(readProjectPart(hash)).toBeUndefined();
  });
});

function page(html: string): HTMLElement {
  const root = document.createElement("div");
  root.innerHTML = html;
  document.body.append(root);
  return root;
}

describe("land", () => {
  it("scrolls to the marked control's row and focuses its password field before its other fields", () => {
    const root = page(`<form data-land="github"><input aria-label="Login"><input type="password" aria-label="Token"></form>`);
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    expect(land(root, { mark: "github", kept: true })).toBe(root.querySelector("form"));
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Token");
    expect(scroll).toHaveBeenCalledTimes(1);
  });

  it("focuses a marked field itself, and scrolls its settings row", () => {
    const root = page(`<div data-row><input data-land="max_sessions" aria-label="Max sessions"></div>`);
    const scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this);
    };
    expect(land(root, { mark: "max_sessions", kept: false })).toBe(root.querySelector("input"));
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Max sessions");
    expect(scrolled).toEqual([root.querySelector("[data-row]")]);
  });

  it("lands on the lock's banner instead of a kept control while the section is locked", () => {
    const root = page(`<p data-land="locked">mini is offline.</p><form data-land="gateway"><input type="password" aria-label="New gateway key"></form>`);
    const scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this);
    };
    expect(land(root, { mark: "gateway", kept: true })).toBe(root.querySelector('[data-land="locked"]'));
    expect(scrolled).toEqual([root.querySelector('[data-land="locked"]')]);
    expect(document.activeElement).toBe(root.querySelector('[data-land="locked"]'));
  });

  it("focuses the chosen option of a marked row of options, not its first", () => {
    const root = page(`<div data-row data-land="effort"><div role="radiogroup"><button role="radio" aria-checked="false">low</button><button role="radio" aria-checked="true">high</button></div></div>`);
    land(root, { mark: "effort", kept: false });
    expect(document.activeElement?.textContent).toBe("high");
  });

  it("focuses the select in a marked settings row", () => {
    const root = page(`<div data-row data-land="pool"><label>When the model pool is spent</label><select aria-label="Pool"><option>a</option></select></div>`);
    expect(land(root, { mark: "pool", kept: false })).toBe(root.querySelector("[data-row]"));
    expect(document.activeElement).toBe(root.querySelector("select"));
  });

  it.each([
    ["button", `<button role="switch" aria-checked="false" disabled>Off</button>`],
    ["select", `<select disabled><option>a</option></select>`],
    ["switch", `<input type="checkbox" role="switch" disabled>`],
  ])("focuses the row itself when its only control is a disabled %s", (_, control) => {
    const root = page(`<div data-land="desktop"><span>Desktop alerts</span>${control}</div>`);
    expect(land(root, { mark: "desktop", kept: false })).toBe(root.querySelector('[data-land="desktop"]'));
    expect(document.activeElement).toBe(root.querySelector('[data-land="desktop"]'));
  });

  it("passes a disabled select for the button after it", () => {
    const root = page(`<div data-land="desktop"><select disabled><option>a</option></select><button>Change</button></div>`);
    land(root, { mark: "desktop", kept: false });
    expect(document.activeElement).toBe(root.querySelector("button"));
  });

  it("does not land until the marked control is on the page", () => {
    const root = page(`<p>loading</p>`);
    expect(land(root, { mark: "update", kept: false })).toBeUndefined();
  });
});
