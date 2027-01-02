import { expect } from "@playwright/test";
import { vimsPage } from "./settings-vims-fixture";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";

const test = settingsTest({
  frames: ["vims"],
  ...vimsPage([
    [2406, 2],
    [2412, 2],
  ]),
});

for (const theme of themes) {
  test(`${theme}: the Vims page matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "vims",
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, "/settings/integrations/vims");
        await expect(pane.getByText("4 of 8 vCPU in use")).toBeVisible();
        return pane;
      },
      app: (pane) => ({ remove: [pane.getByRole("note", { name: "About these settings" })] }),
    });
  });
}
