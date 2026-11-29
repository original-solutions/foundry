import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { resetComposerDrafts } from "./composerDraft";

// Testing Library unmounts after each test only when the runner has global hooks; vitest's are off.
// The task box's drafts live in a module store, so none is carried into the next test.
afterEach(() => {
  cleanup();
  resetComposerDrafts();
});

// jsdom does not implement scrolling; the router asks for it after each navigation. The guide test
// runs under node, with no window.
if (typeof window !== "undefined") window.scrollTo = () => {};
