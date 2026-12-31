import type { FC } from "react";
import { KeyRows, keyGroups } from "./KeySheet";
import { linkButton } from "./Modal";
import { Section, type PageProps } from "./SettingsRow";

const anywhere = keyGroups.find((group) => group.where === "Anywhere")!.keys;

export const SettingsKeyboard: FC<PageProps> = ({ onKeys }) => (
  <Section title="Keyboard" sub="Anywhere in Foundry. Press ? for every key, grouped by where it works." land="keyboard">
    <KeyRows keys={anywhere} className="mt-3 grid gap-x-8 gap-y-2 text-[13px] min-[720px]:grid-cols-2" />
    <button type="button" className={`mt-4 ${linkButton}`} onClick={onKeys}>
      All shortcuts →
    </button>
  </Section>
);
