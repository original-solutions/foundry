import { useId, useState } from "react";
import { outlined } from "./AddAccount";
import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { machineAccess } from "./machineAccess";
import { rove } from "./roving";
import { clearSecret, failure, storeSecret } from "./machineSecrets";
import { button, fieldLook, primaryButton } from "./Modal";

const LABEL = "Route this machine's Claude sessions through a gateway";
const INSTALL = "Set at install (FOUNDRY_GATEWAY_URL)";
const WARNING = "A gateway is for upstreams you are permitted to call. Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions. Foundry does not check what is behind it.";
const NOTE = "While the gateway is on, this machine's sessions use it and the AI accounts list does not apply here. Model and effort defaults still do.";

const row = "box-content flex w-[300px] shrink-0 border-b border-(--set-border) -mb-[0.5px]";
const rowButton = `flex h-[30px] shrink-0 items-center rounded-md px-[11px] text-[12px] leading-[normal] font-semibold whitespace-nowrap text-(--set-text) disabled:cursor-not-allowed disabled:opacity-50 ${outlined}`;

type Result = { text: string; tone: "ok" | "refused" | "unconfirmed"; storing?: boolean } | null;

export function urlSource(machine: MachineView, held: MachineHeld | undefined, here: string | undefined) {
  const gateway = held?.gateway;
  if (!gateway) return undefined;
  if (gateway.url !== undefined) return gateway.url;
  return machine.id === here ? "none" : undefined;
}

function Line({ result }: { result: Result }) {
  if (!result) return null;
  const tone = result.tone === "ok" ? "text-(--set-ok)" : result.tone === "unconfirmed" ? "text-(--set-warn)" : "text-(--set-err)";
  return (
    <p role={result.tone === "ok" ? "status" : "alert"} className={`mt-1 text-[12px] ${tone}`}>
      {result.text}
    </p>
  );
}

function LinkIcon() {
  return (
    <svg viewBox="0 0 14 14" aria-hidden="true" className="h-3.5 w-3.5 shrink-0 overflow-visible fill-(--set-muted)">
      <path d="M9.365 .673q-.53 .069-.994 .294-.335 .168-.629 .39-.168 .126-.769 .728-.602 .602-.633 .673-.095 .181-.061 .366 .034 .181 .167 .314 .134 .13 .328 .161 .199 .027 .366-.072 .055-.027 .643-.608 .588-.581 .728-.68 .547-.376 1.176-.434 .687-.055 1.274 .253 .588 .307 .94 .909 .281 .478 .308 1.053 .027 .57-.212 1.09-.096 .181-.167 .294-.099 .14-.335 .393-.181 .181-.786 .783-1.005 1.022-1.132 1.107-.352 .28-.8 .4-.447 .116-.868 .061-.936-.112-1.538-.84-.126-.141-.205-.195-.075-.058-.174-.086-.222-.068-.434 .045-.209 .109-.281 .335-.041 .167-.006 .307 .034 .14 .16 .308 .646 .813 1.624 1.135 .981 .321 1.975 .068 .728-.195 1.344-.67 .126-.099 1.128-1.1 1.001-1.002 1.097-1.128 .588-.728 .741-1.679 .045-.181 .045-.523 0-.345-.045-.526-.194-1.176-1.004-1.962-.407-.407-.913-.656-.503-.253-1.077-.321-.212-.031-.506-.031-.294 0-.475 .044zM5.349 4.703q-.926 .127-1.682 .701-.126 .113-1.107 1.087-.977 .97-1.131 1.138-.506 .619-.701 1.374-.055 .249-.079 .427-.02 .175-.02 .455 0 .28 .014 .448 .017 .167 .085 .42 .181 .728 .677 1.33 .499 .601 1.172 .936 .728 .352 1.525 .352 .84 0 1.568-.366 .335-.167 .564-.348 .233-.181 .78-.742 .434-.434 .54-.54 .106-.106 .133-.174 .068-.226-.01-.434-.075-.212-.284-.308-.099-.058-.239-.058h-.014q-.14 0-.212 .031-.068 .027-.208 .153-.099 .096-.448 .448l-.027 .028q-.602 .587-.728 .687-.352 .249-.773 .369-.417 .119-.824 .078-.587-.058-1.059-.352-.468-.294-.756-.782-.287-.493-.314-1.07-.027-.581 .212-1.101 .096-.181 .167-.294 .1-.14 .335-.393 .182-.181 .769-.783 1.009-1.008 1.135-1.107 .533-.403 1.234-.475 .561-.041 1.09 .184 .534 .223 .91 .684 .112 .127 .188 .185 .078 .054 .177 .082 .154 .041 .308 0 .154-.041 .273-.161 .12-.12 .147-.294 .028-.178-.041-.331-.03-.083-.164-.243-.13-.161-.27-.301-.406-.393-.926-.636-.516-.246-1.09-.318-.14-.013-.448-.013-.308 0-.448 .027z" />
    </svg>
  );
}

function InfoIcon() {
  return (
    <svg viewBox="0 0 14 14" aria-hidden="true" className="h-3.5 w-3.5 shrink-0 overflow-visible fill-(--set-muted)">
      <path d="M6.692 .602q-1.162 .041-2.228 .505-1.063 .462-1.904 1.268-.837 .804-1.343 1.853-.489 1.008-.602 2.157-.027 .195-.027 .615 0 .42 .027 .615 .113 1.149 .602 2.157 .659 1.401 1.897 2.338 1.241 .936 2.751 1.203 .533 .099 1.135 .099 .755 0 1.432-.154 .68-.153 1.354-.475 1.261-.618 2.163-1.702 .903-1.083 1.255-2.444 .294-1.117 .181-2.252-.113-1.135-.602-2.171-.588-1.203-1.62-2.085-1.029-.881-2.314-1.275-1.008-.307-2.157-.252zM7.66 1.791q1.076 .14 1.992 .68 .916 .54 1.562 1.408 .828 1.104 1.009 2.547 .013 .167 .013 .574 0 .407-.013 .574-.14 1.162-.721 2.13-.582 .963-1.535 1.623-.475 .335-1.049 .561-.575 .222-1.19 .307-.253 .041-.728 .041-.475 0-.728-.041-1.077-.153-1.959-.687-.881-.533-1.527-1.387-.827-1.104-1.009-2.547-.013-.167-.013-.574 0-.407 .013-.574 .14-1.121 .67-2.051 .533-.93 1.432-1.589 .544-.407 1.207-.67 .666-.267 1.326-.325l.253-.027q.096-.014 .475 0 .38 .013 .52 .027zM6.901 4.102q-.181 .027-.321 .167-.209 .212-.154 .506 .054 .294 .321 .42 .099 .041 .253 .041 .253 0 .42-.167 .127-.127 .154-.308 .055-.294-.157-.502-.208-.212-.516-.157zM6.846 6.439q-.253 .086-.379 .308l-.041 .086v2.464q0 .181 .034 .266 .038 .083 .12 .168 .085 .082 .188 .133 .106 .048 .232 .048 .126 0 .229-.048 .106-.051 .188-.133 .085-.085 .12-.168 .037-.085 .037-.266v-2.464l-.041-.086q-.099-.181-.28-.267-.085-.041-.226-.047-.14-.007-.181 .006z" />
    </svg>
  );
}

function Option({ on, active, stop, label, disabled, onPick }: { on: boolean; active: boolean; stop: boolean; label: string; disabled: boolean; onPick: () => void }) {
  const track = on ? "justify-end bg-(--set-accent)" : `justify-start bg-(--set-raised) ${outlined}`;
  return (
    <button type="button" role="radio" aria-checked={active} tabIndex={stop ? 0 : -1} disabled={disabled} onClick={onPick} className={`flex shrink-0 items-center gap-1.5 disabled:cursor-not-allowed disabled:opacity-50 ${active ? "" : "opacity-60"}`}>
      <span className={`flex h-[18px] w-[30px] shrink-0 items-center rounded-[9px] p-0.5 ${track}`}>
        <span className={`h-3.5 w-3.5 shrink-0 rounded-[7px] ${on ? "bg-(--set-on-accent)" : "bg-(--set-muted)"}`} />
      </span>
      <span className={`text-[11px] leading-[normal] whitespace-nowrap ${active ? "text-(--set-text)" : "text-(--set-muted)"}`}>{label}</span>
    </button>
  );
}

export function MachineGateway(props: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string; open?: boolean }) {
  const { machine, held, capabilities, here, open: unfolded = true } = props;
  const id = useId();
  const url = urlSource(machine, held, here);
  const known = url !== undefined;
  const install = url === "install";
  const [saved, setSaved] = useState<{ stored: boolean; was: MachineHeld | undefined } | null>(null);
  if (saved && saved.was !== held) setSaved(null);
  const stored = saved && saved.was === held ? saved.stored : url === "stored";
  const on = install || stored;
  const editable = known && machineAccess(machine, capabilities, here).kept.editable && !install;
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<Result>(null);
  if (!(editable && unfolded) && (editing || value)) {
    setEditing(false);
    setValue("");
  }

  async function run(call: () => Promise<string>, storing: boolean) {
    const was = held;
    setPending(true);
    setResult(null);
    setEditing(false);
    setValue("");
    try {
      const text = await call();
      setSaved({ stored: storing, was });
      setResult({ text, tone: "ok", storing });
    } catch (error) {
      setResult(failure(error, machine.name, storing ? "save" : "clear"));
    } finally {
      setPending(false);
    }
  }

  const open = () => {
    setResult(null);
    setEditing(true);
  };
  const cancel = () => {
    setEditing(false);
    setValue("");
  };
  const pickOff = () => {
    if (stored) void run(async () => {
      await clearSecret(machine.id, "gateway-url");
      return "Gateway URL cleared.";
    }, false);
    else cancel();
  };
  const pickOn = () => {
    if (!on) open();
  };
  const state = !known ? "unknown" : on ? "Set" : "Not set";
  const locked = !editable || pending;
  const shown = result?.tone === "ok" && (!known || result.storing !== on) ? null : result;
  if (!unfolded) return <Line result={shown} />;

  return (
    <section aria-labelledby={id} data-testid="model-gateway-section" className="flex w-[300px] max-w-full flex-col items-start pt-6 font-flow">
      <div className={`${row} h-[59.5px] flex-col gap-0.5 pb-2`}>
        <h3 id={id} className="text-[13px] leading-[normal] font-semibold whitespace-nowrap text-(--set-text)">
          Model gateway
        </h3>
        <p className="w-full text-[12px] leading-[17px] text-(--set-dim)">Off by default. Sessions on {machine.name} sign in with the AI accounts list.</p>
      </div>
      <div className={`${row} h-[85.5px] flex-col items-start gap-2.5 py-[11px]`}>
        <p id={`${id}-switch`} className="w-full text-[13px] leading-[18px] text-(--set-text)">
          {LABEL}
        </p>
        <div role="radiogroup" aria-labelledby={`${id}-switch`} title={install ? INSTALL : undefined} onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")} className="flex shrink-0 items-center gap-3.5">
          <Option on={false} active={known && !on} stop={!on} label="Off · default" disabled={locked} onPick={pickOff} />
          <Option on active={known && on} stop={on} label="On · shown below" disabled={locked} onPick={pickOn} />
        </div>
      </div>
      <div role="group" aria-label="Gateway URL" className={`${row} h-[51.5px] items-center gap-3 py-[11px]`}>
        <LinkIcon />
        <span className="w-[110px] shrink-0 text-[13px] leading-[normal] text-(--set-text)">Gateway URL</span>
        <span className="flex-1 font-flow-mono text-[12px] leading-[normal] text-(--set-muted)">{state}</span>
        {editable && (
          <button type="button" className={rowButton} disabled={pending} onClick={open}>
            {stored ? "Replace" : "Set"}
          </button>
        )}
      </div>
      {!known && <p className="mt-1 text-[12px] leading-[normal] text-(--set-muted)">{machine.name} does not report its gateway yet, so it cannot be changed here.</p>}
      {install && <p className="mt-1 text-[12px] leading-[normal] text-(--set-muted)">{INSTALL}, so it cannot be changed here.</p>}
      {editing && (
        <form
          className="flex w-full flex-col gap-1 py-2"
          onSubmit={(e) => {
            e.preventDefault();
            const sent = value.trim();
            if (!sent || pending) return;
            void run(async () => {
              await storeSecret(machine.id, "gateway-url", sent);
              return "Gateway URL stored. Sessions started from now on use it.";
            }, true);
          }}
        >
          <input
            className={`w-full rounded ${fieldLook} px-2 py-1 text-sm`}
            aria-label="New gateway URL"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://"
            value={value}
            onChange={(e) => setValue(e.target.value)}
          />
          <div className="flex gap-2">
            <button type="submit" className={primaryButton} aria-label="Save gateway URL" disabled={!value.trim() || pending}>
              Save
            </button>
            <button type="button" className={button} onClick={cancel}>
              Cancel
            </button>
          </div>
        </form>
      )}
      <Line result={shown} />
      <p className="w-full text-[12px] leading-[normal] text-(--set-muted)">Gateway key: under Kept on this machine.</p>
      <div className="h-2.5 w-px shrink-0" />
      <div className={`flex w-full shrink-0 items-start gap-2.5 rounded-lg bg-(--set-card) px-3 py-2.5 ${outlined}`}>
        <InfoIcon />
        <p className="flex-1 text-[12px] leading-[17px] text-(--set-muted)">{WARNING}</p>
      </div>
      <div className="flex w-full shrink-0 pt-2.5">
        <p className="flex-1 text-[12px] leading-[17px] text-(--set-dim)">{NOTE}</p>
      </div>
    </section>
  );
}
