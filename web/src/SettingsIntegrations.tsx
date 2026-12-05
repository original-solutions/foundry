import { Link } from "@tanstack/react-router";
import { useId, useState, type FC } from "react";
import { ApiError, saveVimsHost, type VimsHost } from "./api";
import { integrationOf, integrations, vimsSettings, type IntegrationId } from "./integrations";
import { field } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { Page, Row, type PageProps } from "./SettingsPage";

export const parseOwners = (text: string): string[] => text.split(",").map((o) => o.trim()).filter((o) => o !== "");

function texts(v: VimsHost) {
  return { owners: v.owners.join(", "), login: v.login, vcpu_limit: String(v.vcpu_limit), relay: v.relay === true };
}
type Texts = ReturnType<typeof texts>;
type TextKey = Exclude<keyof Texts, "relay">;

const normal = (t: Texts): Texts => ({ owners: parseOwners(t.owners).join(", "), login: t.login.trim(), vcpu_limit: t.vcpu_limit.trim(), relay: t.relay });

const defs: (Field<Texts> & { name: string; help: string; kind?: "switch" })[] = [
  { key: "owners", label: "Vims owners", name: "Owners", help: "The GitHub owners whose repos may run on Vims, separated by commas. Matched in any case." },
  { key: "login", label: "Vims login", name: "Login", help: "The one GitHub login Vims runs act as." },
  { key: "vcpu_limit", label: "Vims vCPU limit", name: "vCPU limit", help: "Vims's account quota: the vCPU every Vims project's running workspaces are counted against.", numeric: true },
  {
    key: "relay",
    label: "Vims relay",
    name: "Relay",
    help: "Marks new claims on Vims as relay runs, which build in a session you can open once relay sessions ship. While it is on, or a relay run has not ended, a machine on an older build cannot join. Turning it off sends new claims back to headless turns and lets relay runs finish.",
    kind: "switch",
    show: (v) => (v ? "on" : "off"),
  },
];

export function refusalKey(field: string | undefined): keyof Texts | undefined {
  return field === "owners" || field === "login" || field === "vcpu_limit" || field === "relay" ? field : undefined;
}

export const SettingsIntegrations: FC<PageProps & { integration?: string }> = ({ state, integration }) => {
  if (integration === undefined) {
    return (
      <Page title="Integrations">
        <p className="text-sm text-neutral-400">The hosts runs can build on besides the fleet.</p>
        <ul aria-label="Integrations" className="mt-4 flex flex-col divide-y divide-neutral-800 border-y border-neutral-800">
          {integrations.map((i) => (
            <li key={i.id}>
              <Link to="/settings/integrations/$integration" params={{ integration: i.id }} className="block py-2.5 text-sm hover:bg-neutral-900">
                <span className="font-medium text-neutral-100">{i.label}</span>
                <span className="mt-0.5 block truncate text-xs text-neutral-500">{i.summary(state.settings.host)}</span>
              </Link>
            </li>
          ))}
        </ul>
      </Page>
    );
  }
  const found = integrationOf(integration);
  if (!found)
    return (
      <Page title={integration}>
        <p className="text-sm text-neutral-400">No integration {integration}</p>
        <Link to="/settings/$category" params={{ category: "integrations" }} className="mt-2 inline-block text-sm text-sky-300 hover:underline">
          Settings → Integrations
        </Link>
      </Page>
    );
  const Form = pages[found.id as IntegrationId];
  return (
    <Page title={found.label}>
      <Form state={state} />
    </Page>
  );
};

function VimsForm({ state }: { state: PageProps["state"] }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [answered, setAnswered] = useState<{ value: VimsHost; seq: number }>();
  const saved = answered && answered.seq === state.settings.seq ? answered.value : vimsSettings(state.settings.host);
  const now = texts(saved);
  const compare = (a: Texts, b: Texts) => diff(normal(a), normal(b), defs);
  const draft = useReviewDraft(now, compare, (key, value) => compare(now, { ...now, [key]: value }).length === 0);
  const { values } = draft;
  const changes = compare(now, values);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof Texts>(key: K, value: Texts[K]) => {
    setRefusals((r) => r.filter((x) => x.key !== key && x.key !== undefined));
    draft.set({ [key]: value } as Partial<Texts>);
  };
  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const refuse = (found: Refusal[]) => {
      setRefusals(found);
      return found;
    };
    const limit = values.vcpu_limit.trim() === "" ? NaN : Number(values.vcpu_limit);
    if (!Number.isInteger(limit) || limit < 1 || limit > 4294967295) return refuse([{ key: "vcpu_limit", message: "The vCPU limit must be a whole number, 1 or more" }]);
    const sent = Object.keys(draft.edits) as (keyof Texts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveVimsHost({ owners: parseOwners(values.owners), login: values.login.trim(), vcpu_limit: limit, relay: values.relay });
      setAnswered({ value: answer, seq: state.settings.seq });
      const landed = texts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<Texts>);
      return refuse([]);
    } catch (e) {
      settle({});
      const message = e instanceof Error ? e.message : "The settings were not saved.";
      return refuse([{ key: refusalKey(e instanceof ApiError ? e.field : undefined), message }]);
    }
  };

  return (
    <>
      {refusals.filter((r) => r.key === undefined && r.message).map((r) => (
        <p key={r.message} role="alert" className="mb-2 text-xs text-red-400">
          {r.message}
        </p>
      ))}
      <div>
        {defs.map((def) => {
          const key = def.key;
          const control = `${id}-${key}`;
          const note = refusals.find((r) => r.key === key);
          const isStale = stale.includes(key);
          return (
            <Row
              key={key}
              label={def.name}
              help={def.help}
              htmlFor={control}
              changed={changes.some((c) => c.key === key)}
              stale={isStale}
              note={
                (note || isStale) && (
                  <p role={note ? "alert" : undefined} className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>
                    {note ? note.message : `This changed elsewhere, to ${def.show ? def.show(now[key]) : String(now[key])}, since you edited it.`}
                  </p>
                )
              }
            >
              {def.kind === "switch" ? (
                <input id={control} type="checkbox" checked={values.relay} onChange={(e) => set("relay", e.target.checked)} />
              ) : (
                <input
                  id={control}
                  autoComplete="off"
                  spellCheck={false}
                  {...(def.numeric ? { type: "number", inputMode: "numeric" as const } : {})}
                  value={values[key as TextKey]}
                  onChange={(e) => set(key as TextKey, e.target.value)}
                  className={`${field}${def.numeric ? "" : " font-mono"}`}
                />
              )}
            </Row>
          );
        })}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}

const pages: Record<IntegrationId, FC<{ state: PageProps["state"] }>> = { vims: VimsForm };
