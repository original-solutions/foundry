import { Link } from "@tanstack/react-router";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview } from "./api";
import { emptyState } from "./fleet";
import { SettingsCouncil } from "./SettingsCouncil";
import { SettingsDirector } from "./SettingsDirector";
import { SettingsFactory } from "./SettingsFactory";
import { SettingsIntegrations } from "./SettingsIntegrations";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const overview: FactoryOverview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
const none = { decided: 0, unchanged: 0 };
const props = () => pageProps({ state: { ...emptyState, synced: true, settings: settings({}) } });

type Field = HTMLInputElement | HTMLSelectElement;

const forms: { form: string; page: () => ReactElement; field: () => Promise<Field>; value: string }[] = [
  { form: "Director", page: () => <SettingsDirector {...props()} />, field: () => screen.findByRole<Field>("spinbutton", { name: "Answers per issue" }), value: "3" },
  { form: "Council", page: () => <SettingsCouncil {...props()} />, field: async () => within(await screen.findByRole("region", { name: "Correctness" })).getByLabelText<Field>("Effort"), value: "low" },
  { form: "Integrations", page: () => <SettingsIntegrations {...props()} integration="vims" />, field: () => screen.findByLabelText<Field>("Login"), value: "bot" },
  { form: "Factory", page: () => <SettingsFactory {...props()} />, field: () => screen.findByRole<Field>("spinbutton", { name: "Runs at once" }), value: "5" },
];

describe.each(forms)("leaving the $form form", ({ page, field, value }) => {
  async function open() {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    fakeDaemon({
      "GET /api/factory": () => json(200, overview),
      "GET /api/director/learnings": () => json(200, { learnings: [] }),
      "GET /api/director/counts": () => json(200, { needs_info: none, stuck_retry: none }),
    });
    const { router } = await renderApp(
      <>
        <Link to="/settings/$category" params={{ category: "browser" }}>
          Away
        </Link>
        {page()}
      </>,
    );
    const leave = () => fireEvent.click(screen.getByRole("link", { name: "Away" }));
    return { confirm, leave, path: () => router.state.location.pathname };
  }

  it("asks with an unsaved edit, and Cancel stays with the edit", async () => {
    const { confirm, leave, path } = await open();
    fireEvent.change(await field(), { target: { value } });
    expect(screen.getByRole("region", { name: "Unsaved changes" })).toBeDefined();
    leave();
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
    expect(path()).toBe("/");
    expect((await field()).value).toBe(value);
  });

  it("leaves without asking when nothing was edited", async () => {
    const { confirm, leave, path } = await open();
    await field();
    leave();
    await waitFor(() => expect(path()).toBe("/settings/browser"));
    expect(confirm).not.toHaveBeenCalled();
  });
});
