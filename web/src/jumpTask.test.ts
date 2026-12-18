import { describe, expect, it, vi } from "vitest";
import type { Project } from "./api";
import { newTask, taskActs } from "./jumpTask";

const project = (id: string, name: string): Project => ({ id, name, repo: `/tmp/${name}.git` });
const docs = project("p1", "docs-site");
const shop = project("p2", "storefront");
const billing = project("p3", "billing-api");
const projects = [docs, shop, billing];

describe("newTask", () => {
  it("names a new task with what was typed, and leaves the project to the task box on a fleet of one project", () => {
    expect(newTask("  add   search ", [docs])).toEqual(expect.objectContaining({ kind: "workspace", name: "add search", title: "New task “add search”", project: undefined }));
    expect(newTask("   ", [docs]).name).toBe("");
  });

  it("takes a project named as the first word, with or without a colon, and leaves it out of the task", () => {
    expect(newTask("storefront add a dark mode toggle", projects)).toMatchObject({ name: "add a dark mode toggle", title: "New task “add a dark mode toggle” in storefront", project: shop, chosen: "named" });
    expect(newTask("Billing-API: retry the webhook", projects)).toMatchObject({ name: "retry the webhook", project: billing, chosen: "named" });
  });

  it("keeps a project's name as the task when it is all that was typed or is not the first word", () => {
    expect(newTask("storefront", projects, { here: "p3" })).toMatchObject({ name: "storefront", project: billing, chosen: "here" });
    expect(newTask("fix the storefront header", projects)).toMatchObject({ name: "fix the storefront header", project: docs, chosen: "first" });
  });

  it("falls back to the open terminal's project, then the project Flow shows only, then the first project", () => {
    expect(newTask("fix it", projects, { here: "p2", filter: "p3" })).toMatchObject({ project: shop, chosen: "here" });
    expect(newTask("fix it", projects, { filter: "p3" })).toMatchObject({ project: billing, chosen: "filter" });
    expect(newTask("fix it", projects, { here: "gone", filter: "gone" })).toMatchObject({ project: docs, chosen: "first", title: "New task “fix it” in docs-site" });
  });
});

describe("taskActs", () => {
  it("offers the task in its own project first, then in each other project, each opening the task box there", () => {
    const onNewTask = vi.fn();
    const acts = taskActs(newTask("fix it", projects, { here: "p2" }), projects, onNewTask);

    expect(acts.map((a) => a.label)).toEqual(["New task in storefront", "New task in docs-site", "New task in billing-api"]);
    acts[2].run();
    expect(onNewTask).toHaveBeenCalledWith({ project: "p3", task: "fix it", name: "" });
  });

  it("offers nothing without a project to choose or a way to open the task box", () => {
    expect(taskActs(newTask("fix it", [docs]), [docs], vi.fn())).toEqual([]);
    expect(taskActs(newTask("fix it", projects), projects, undefined)).toEqual([]);
  });
});
