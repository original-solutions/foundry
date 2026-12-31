import { useId, type FC, type ReactNode } from "react";
import { blockedHint, type DesktopStatus } from "./AlertsBell";
import { notifyChoices, type Notify } from "./notify";
import { Row, Section, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

const permission: Record<Exclude<DesktopStatus, "allowed">, string> = { unsupported: "not supported", blocked: "blocked", ask: "not asked yet" };

export const SettingsNotifications: FC<PageProps> = ({ notify: { notify, desktop, onChoose } }) => (
  <Section
    title="Notifications"
    sub="When a session you're not looking at finishes its turn or needs you. Each one reaches you once."
    land="notifications"
  >
    <Choice name="cards" checked={notify.cards} onChange={(cards) => onChoose({ cards })} />
    <Choice
      name="desktop"
      help={
        <>
          {blockedHint[desktop] ?? notifyChoices.desktop.help}
          {desktop !== "allowed" && <span className="mt-0.5 block">{`Browser permission ${permission[desktop]}`}</span>}
        </>
      }
      checked={notify.desktop && desktop === "allowed"}
      disabled={desktop === "blocked" || desktop === "unsupported"}
      onChange={(on) => onChoose({ desktop: on })}
    />
    <Choice name="away" checked={notify.away} onChange={(away) => onChoose({ away })} />
    <p className="mt-3 text-[12px] leading-[17px] text-(--set-dim)">Always on: the tab title and icon show what needs you, and a screen reader hears each one.</p>
  </Section>
);

function Choice({ name, help, checked, disabled, onChange }: { name: keyof Notify; help?: ReactNode; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  const id = useId();
  const { label, help: usual } = notifyChoices[name];
  return (
    <Row label={label} help={help ?? usual} htmlFor={id} land={name}>
      <span className="flex items-center gap-3 sm:justify-end">
        <span className="text-sm font-semibold text-(--set-muted)">{checked ? "On" : "Off"}</span>
        <Switch id={id} label={label} checked={checked} disabled={disabled} onChange={onChange} />
      </span>
    </Row>
  );
}
