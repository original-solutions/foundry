import { Link } from "@tanstack/react-router";
import { useId, useState, type FC } from "react";
import { ApiError, saveVimsHost, type VimsHost } from "./api";
import type { MachineView } from "./fleet";
import { integrationOf, integrations, vimsSettings, type IntegrationId } from "./integrations";
import { field } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { Page, Row, type PageProps } from "./SettingsRow";

const VCPU_MAX = 4294967295;

function texts(v: VimsHost) {
  return { login: v.login, vcpu_limit: String(v.vcpu_limit), relay: v.relay === true };
}
type Texts = ReturnType<typeof texts>;
type TextKey = Exclude<keyof Texts, "relay">;

const normal = (t: Texts): Texts => ({ login: t.login.trim(), vcpu_limit: t.vcpu_limit.trim(), relay: t.relay });

const defs: (Field<Texts> & { name: string; help: string; kind?: "switch" })[] = [
  { key: "login", label: "Vims login", name: "Login", help: "The one GitHub login Vims runs act as." },
  { key: "vcpu_limit", label: "Vims vCPU limit", name: "vCPU limit", help: "Vims's account quota: the vCPU every Vims project's running workspaces are counted against.", numeric: true },
  {
    key: "relay",
    label: "Vims relay",
    name: "Relay",
    help: "Marks new claims on Vims as relay runs, which build in a session you can open once relay sessions ship. While it is on, or a relay run has not ended, a machine on an older build cannot join. Turning it off marks new claims as headless again and lets relay runs finish.",
    kind: "switch",
    show: (v) => (v ? "on" : "off"),
  },
];

export function refusalKey(field: string | undefined): keyof Texts | undefined {
  return field === "login" || field === "vcpu_limit" || field === "relay" ? field : undefined;
}

export const SettingsIntegrations: FC<PageProps & { integration?: string }> = ({ state, machines, integration }) => {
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
      <Form state={state} machines={machines} />
    </Page>
  );
};

function VimsForm({ state, machines }: { state: PageProps["state"]; machines: MachineView[] }) {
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
    if (!Number.isInteger(limit) || limit < 1) return refuse([{ key: "vcpu_limit", message: "The vCPU limit must be a whole number, 1 or more" }]);
    if (limit > VCPU_MAX) return refuse([{ key: "vcpu_limit", message: `The vCPU limit must be a whole number, 1 or more, and at most ${VCPU_MAX.toLocaleString("en-US")}` }]);
    const sent = Object.keys(draft.edits) as (keyof Texts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveVimsHost({ login: values.login.trim(), vcpu_limit: limit, relay: values.relay });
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
        <Row label="Token" help="Each machine keeps its own Vims token. Set it on the machine's page, under Kept on this machine.">
          <ul aria-label="Vims token on each machine" className="flex flex-col gap-1 text-sm">
            {machines
              .filter((m) => m.listed)
              .map((m) => {
                const set = state.held[m.id]?.vims;
                return (
                  <li key={m.id} className="flex items-baseline gap-2">
                    <Link to="/settings/machines/$machine" params={{ machine: m.id }} hash="vims" className="text-sky-300 hover:underline">
                      {m.name}
                    </Link>
                    <span className={set === true ? "text-neutral-300" : "text-neutral-500"}>{set === true ? "Set" : set === false ? "Not set" : "unknown"}</span>
                  </li>
                );
              })}
          </ul>
        </Row>
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}

const pages: Record<IntegrationId, FC<{ state: PageProps["state"]; machines: MachineView[] }>> = { vims: VimsForm };
