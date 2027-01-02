import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Page, Section } from "./SettingsRow";

describe("Page", () => {
  it("names its region by its heading and describes it by its intro, with the action in its head", () => {
    render(
      <Page title="Skills" intro="Skills kept for the whole fleet." action={<button type="button">Add skills</button>}>
        <p>body</p>
      </Page>,
    );
    const page = screen.getByRole("region", { name: "Skills" });
    expect(screen.getByRole("heading", { level: 2, name: "Skills" })).toBeDefined();
    expect(document.getElementById(page.getAttribute("aria-describedby")!)?.textContent).toBe("Skills kept for the whole fleet.");
    expect(within(page.querySelector("header")!).getByRole("button", { name: "Add skills" })).toBeDefined();
    expect(page.querySelector("header")!.contains(screen.getByText("body"))).toBe(false);
  });

  it("keeps its name and description when its head is hidden", () => {
    render(
      <Page title="Skills" intro="Skills kept for the whole fleet." action={<button type="button">Add skills</button>} headless>
        body
      </Page>,
    );
    const page = screen.getByRole("region", { name: "Skills" });
    expect(page.querySelector("header")!.classList.contains("hidden")).toBe(true);
    expect(document.getElementById(page.getAttribute("aria-describedby")!)?.textContent).toBe("Skills kept for the whole fleet.");
  });

  it("has no description without an intro", () => {
    render(<Page title="Vims">body</Page>);
    expect(screen.getByRole("region", { name: "Vims" }).getAttribute("aria-describedby")).toBeNull();
  });
});

describe("Section", () => {
  it("names its region by its heading, describes it by its line, and holds its action in its head", () => {
    render(
      <Section title="Coordinator order" sub="The first machine online in this order coordinates the fleet." action={<button type="button">Move</button>} land="order">
        <p>body</p>
      </Section>,
    );
    const section = screen.getByRole("region", { name: "Coordinator order" });
    expect(screen.getByRole("heading", { level: 3, name: "Coordinator order" })).toBeDefined();
    expect(document.getElementById(section.getAttribute("aria-describedby")!)?.textContent).toBe("The first machine online in this order coordinates the fleet.");
    expect(within(section.querySelector("header")!).getByRole("button", { name: "Move" })).toBeDefined();
    expect(section.getAttribute("data-land")).toBe("order");
  });

  it("takes the heading id it is given, so a caller can point at it", () => {
    render(
      <Section id="update-head" title="Update">
        body
      </Section>,
    );
    expect(screen.getByRole("heading", { name: "Update" }).id).toBe("update-head");
  });
});
