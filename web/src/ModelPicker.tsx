import { Fragment, useState, type ReactElement, type ReactNode } from "react";
import { Popover } from "radix-ui";
import { CheckIcon, PencilIcon, SearchIcon } from "./accountIcons";
import { GROK_DEFAULT_MODEL, KNOWN_MODELS, providerLabel, type SessionProvider } from "./accounts";
import { outlined, shadow } from "./AddAccount";

export const popover = `z-50 flex items-start overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;

export interface ProviderChoice {
  current: SessionProvider;
  offered: boolean | readonly SessionProvider[];
  missing?: string | readonly string[];
  disabled?: boolean;
  onPick: (provider: SessionProvider) => void;
}

const row = "flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-[12px] whitespace-nowrap";
const chosenRow = "bg-(--set-raised) font-semibold text-(--set-text)";

function ProviderRail({ current, offered, missing, disabled, onPick }: ProviderChoice) {
  const choices = typeof offered === "boolean" ? (offered ? (["claude", "codex"] as const) : []) : offered;
  const notes = typeof missing === "string" ? [missing] : (missing ?? []);
  const besideNotes = notes.length > 0 ? "max-md:[@media(max-height:420px)]:w-28" : "";
  const twoColumns = "max-md:[@media(max-height:420px)]:grid max-md:[@media(max-height:420px)]:w-48 max-md:[@media(max-height:420px)]:grid-cols-2";
  const namesBesideNotes = notes.length > 0 && choices.length > 2 ? twoColumns : besideNotes;
  const inOneRow = notes.length > 0 ? "" : "max-md:[@media(max-height:420px)]:flex-row";
  const namesWidth = notes.length > 0 ? "" : "max-md:[@media(max-height:420px)]:w-auto";
  return (
    <>
      {choices.length > 0 ? (
        <div role="group" aria-label="Provider" className={`flex w-full shrink-0 flex-col items-start gap-0.5 ${namesBesideNotes} ${inOneRow}`}>
          {choices.map((provider) => (
            <button key={provider} type="button" aria-pressed={provider === current} disabled={disabled} onClick={() => onPick(provider)} className={`${row} ${namesWidth} text-left disabled:opacity-50 ${provider === current ? chosenRow : "text-(--set-muted)"}`}>
              {providerLabel(provider)}
            </button>
          ))}
        </div>
      ) : (
        <div data-testid="provider" className={`${row} ${chosenRow} ${besideNotes}`}>
          {providerLabel("claude")}
        </div>
      )}
      {notes.length > 0 && (
        <div className="contents max-md:[@media(max-height:420px)]:block max-md:[@media(max-height:420px)]:min-w-0 max-md:[@media(max-height:420px)]:flex-1 max-md:[@media(max-height:420px)]:px-2.5 max-md:[@media(max-height:420px)]:text-[11px] max-md:[@media(max-height:420px)]:leading-[15px]">
          {notes.map((note) => (
            <Fragment key={note}>
              <p className="w-full px-2.5 py-1 text-[11px] leading-[15px] break-words text-(--set-dim) max-md:[@media(max-height:420px)]:inline max-md:[@media(max-height:420px)]:p-0">{note}</p>{" "}
            </Fragment>
          ))}
        </div>
      )}
    </>
  );
}

function TypedModel({ model, empty, onModel, onDone }: { model: string; empty: string; onModel: (model: string) => void; onDone: () => void }) {
  return (
    <div className="flex w-full shrink-0 items-center gap-2 px-3 py-2.5">
      <PencilIcon className="text-(--set-dim)" />
      <input
        autoFocus
        aria-label="Model"
        placeholder={empty}
        value={model}
        onChange={(event) => onModel(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter") return;
          event.preventDefault();
          onDone();
        }}
        className="min-w-0 flex-1 bg-transparent py-1 text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
      />
    </div>
  );
}

function ModelRows({ model, models, unset, onPick }: { model: string; models?: string[]; unset?: string; onPick: (model: string) => void }) {
  const listed = unset === undefined ? (models ?? KNOWN_MODELS) : [...new Set(["", ...(models ?? []), model])];
  const named = (m: string) => m || (unset ?? "");
  const known = listed.includes(model);
  const [search, setSearch] = useState("");
  const [custom, setCustom] = useState(!known);
  const needle = search.trim().toLowerCase();
  const shown = listed.filter((m) => named(m).toLowerCase().includes(needle));
  return (
    <div className="flex min-h-0 w-full flex-col items-start [@media(max-height:420px)]:shrink-0">
      <div className="flex w-full shrink-0 items-center gap-2 border-b border-(--set-border) px-3 py-2.5 [@media(max-height:420px)]:py-1.5">
        <SearchIcon className="text-(--set-dim)" />
        <input
          aria-label="Search models"
          placeholder="Search models"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          className="min-w-0 flex-1 bg-transparent text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
        />
      </div>
      <div className="flex w-full flex-col items-start gap-px overflow-y-auto p-1.5 [@media(max-height:420px)]:max-h-32">
        <div role="group" aria-label="Models" className="contents">
          {shown.map((m) => (
            <button
              key={m}
              type="button"
              aria-pressed={m === model}
              onClick={() => onPick(m)}
              className={`flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-left text-[13px] text-(--set-text) ${m === model ? "bg-(--set-raised) font-semibold" : ""}`}
            >
              <span className="flex-1">{named(m)}</span>
              {m === model && <CheckIcon className="text-(--set-accent-text)" />}
            </button>
          ))}
        </div>
        {models === undefined && (custom ? (
          <div className={`flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[3px] ${known ? "" : "bg-(--set-raised)"}`}>
            <PencilIcon className="text-(--set-dim)" />
            <input
              autoFocus={known}
              aria-label="Custom model"
              placeholder="Model name"
              defaultValue={known ? "" : model}
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                event.preventDefault();
                const typed = event.currentTarget.value.trim();
                if (typed === "") return;
                onPick(typed);
              }}
              className={`min-w-0 flex-1 bg-transparent py-1 text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim) ${known ? "" : "font-semibold"}`}
            />
          </div>
        ) : (
          <button type="button" onClick={() => setCustom(true)} className="flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-left text-[13px] whitespace-nowrap text-(--set-muted)">
            <PencilIcon />
            Custom model…
          </button>
        ))}
      </div>
    </div>
  );
}

export function ModelPicker({
  model,
  models,
  providers,
  onModel,
  trigger,
  children,
  keepOpen = false,
  disabled = false,
}: {
  model: string;
  models?: string[];
  providers?: ProviderChoice;
  onModel: (model: string) => void;
  trigger: (open: boolean) => ReactElement;
  children?: ReactNode;
  keepOpen?: boolean;
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const done = () => {
    if (!keepOpen) setOpen(false);
  };
  const pick = (next: string) => {
    onModel(next);
    done();
  };
  const provider = providers?.current ?? "claude";
  const unset = provider === "grok" ? GROK_DEFAULT_MODEL : undefined;
  return (
    <Popover.Root open={open} onOpenChange={(next) => setOpen(next && !disabled)}>
      <Popover.Trigger asChild>{trigger(open)}</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content data-page-anchored="" data-testid="model-picker-popover" side="bottom" align="start" sideOffset={3} collisionPadding={8} className={`${popover} max-h-(--radix-popover-content-available-height) w-[460px] max-w-[calc(100vw-16px)] overflow-y-auto max-md:flex-col`}>
          <div className="mr-[-0.5px] box-content flex w-[119.5px] shrink-0 flex-col items-start gap-0.5 self-stretch border-r border-(--set-border) p-1.5 max-md:mr-0 max-md:mb-[-0.5px] max-md:h-auto max-md:w-[calc(100%-12px)] max-md:border-r-0 max-md:border-b max-md:[@media(max-height:420px)]:flex-row max-md:[@media(max-height:420px)]:items-center">
            <ProviderRail {...(providers ?? { current: "claude", offered: false, onPick: () => {} })} />
          </div>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col items-start self-stretch max-md:w-full">
            {models?.length === 0 ? <TypedModel model={model} empty={unset ?? "Model name"} onModel={onModel} onDone={done} /> : <ModelRows key={provider} model={model} models={models} unset={unset} onPick={pick} />}
            {children}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
