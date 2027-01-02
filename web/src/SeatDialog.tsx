import { Link } from "@tanstack/react-router";
import { Dialog, DropdownMenu } from "radix-ui";
import { useId, useState } from "react";
import { ChevronIcon } from "./accountIcons";
import { BackTo, compactCancelButton, compactPrimaryButton, focusRing, Foot, outlined, Shell } from "./AccountDialog";
import { providerLabel } from "./accounts";
import { SeatInfoIcon, SeatWarnIcon } from "./councilIcons";
import { backToClaude, nextSeat, seatMissing, type SeatDraft } from "./gateSeats";
import type { AddedLens, CouncilSeat } from "./generated/wire";
import { MD, useMediaQuery } from "./media";
import { NEW_MEMBER, offeredModels, withModel, ordinal, type MemberTexts } from "./memberFields";
import { AgentField, Alert, card, EffortField, ModelField, RunsOn, type Fleet } from "./memberParts";
import { useReturnFocus } from "./Modal";
import { CHOOSE_MODEL } from "./SettingsFactory";
import { allLenses, councilLenses, lensNamed } from "./settingSpots";
import { ArrowUpRightIcon, ChevronRightIcon } from "./workflowIcons";

const dropdown = `z-50 overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] shadow-[0_7px_24px_var(--set-shadow)] ${outlined}`;
const heading = "text-[13px] leading-4 font-semibold text-(--set-text) max-md:ml-0.5 max-md:font-normal max-md:text-(--set-muted)";
const picked = `relative flex h-[34px] w-full items-center rounded-[7px] text-left text-[13px] max-md:h-[49px] max-md:rounded-[9px] max-md:text-[15px] ${card} ${focusRing}`;

const INTENT_CARD = "Does it do what the issue asked, and nothing else?";

export const newSeat = (): SeatDraft => ({ lens: councilLenses[0]!.lens, texts: NEW_MEMBER });

interface PickProps {
  fleet: Fleet;
  texts: MemberTexts;
  disabled: boolean;
  labelledBy: string;
  onChange: (next: MemberTexts) => void;
}

function ModelPick({ fleet, texts, disabled, labelledBy, onChange }: PickProps) {
  const offered = offeredModels(texts, fleet.state, fleet.machines);
  if (texts.provider === "claude" || offered.length === 0) {
    const { factoryModel, state, machines } = fleet;
    return <ModelField {...{ texts, state, machines, factoryModel, disabled, onChange }} member="dialog" aria-labelledby={labelledBy} />;
  }
  const name = providerLabel(texts.provider);
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger disabled={disabled} aria-labelledby={`${labelledBy} ${labelledBy}-value`} className={`${picked} pr-[11px] pl-3 disabled:opacity-50`}>
        <span id={`${labelledBy}-value`} className={`min-w-0 flex-1 truncate leading-4 font-medium ${texts.model ? "text-(--set-text)" : "text-(--set-muted)"}`}>
          {texts.model || CHOOSE_MODEL}
        </span>
        <ChevronIcon className="shrink-0 text-(--set-muted)" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content loop style={{ outline: undefined }} data-testid="models-menu" aria-label={`Models available on ${name}`} side="top" align="start" sideOffset={6} collisionPadding={8} className={`${dropdown} max-h-(--radix-dropdown-menu-content-available-height) w-(--radix-dropdown-menu-trigger-width) overflow-y-auto px-1.5 pt-3 pb-2.5`}>
          <p className="mb-[13px] truncate px-[7px] text-[12px] leading-[15px] font-semibold text-(--set-muted)">Available on {name}</p>
          <DropdownMenu.RadioGroup value={texts.model} onValueChange={(model) => onChange(withModel(texts, model, offered))}>
            {[...new Set(offered.map((o) => o.model))].map((model, at) => {
              const lit = texts.model ? model === texts.model : at === 0;
              return (
                <DropdownMenu.RadioItem
                  key={model}
                  value={model}
                  className={`not-last:mb-[3px] flex h-[38px] w-full cursor-pointer items-center truncate rounded-[5px] px-[9px] pb-[3px] text-left text-[13px] ${focusRing} focus-visible:-outline-offset-2 ${lit ? "bg-(--set-accent-wash) font-semibold text-(--set-accent-text)" : "font-medium text-(--set-text) data-highlighted:bg-(--set-raised)"}`}
                >
                  {model}
                </DropdownMenu.RadioItem>
              );
            })}
          </DropdownMenu.RadioGroup>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function adviceOn(draft: SeatDraft, others: { at: number; seat: SeatDraft }[], factoryModel: string | undefined): { warn: boolean; text: string } | undefined {
  const { lens, texts } = draft;
  const agent = providerLabel(texts.provider);
  if (seatMissing(texts)) {
    if (texts.model) return { warn: false, text: "Choose an effort to continue." };
    const theirs = factoryModel ? `Factory’s ${factoryModel} model` : "Factory’s model";
    return { warn: false, text: `${theirs} isn’t available on ${agent}. Choose ${/^[AEIOU]/.test(agent) ? "an" : "a"} ${agent} model to continue.` };
  }
  const twin = others.find(({ seat }) => seat.lens === lens && seat.texts.provider === texts.provider);
  if (twin) return { warn: true, text: `Seat ${ordinal(twin.at)} uses this agent and lens. Choose another provider for an independent perspective.` };
  return undefined;
}

interface SeatDialogProps {
  fleet: Fleet;
  seats: SeatDraft[];
  lenses: AddedLens[] | undefined;
  at?: number;
  seat: SeatDraft;
  stored?: CouncilSeat;
  disabled: boolean;
  problem?: string;
  onClose: () => void;
  onApply: (seat: SeatDraft) => void;
  onRemove?: () => void;
  onAddLens: (seat: SeatDraft) => void;
}

export function SeatDialog({ fleet, seats, lenses, at, seat, stored, disabled, problem, onClose, onApply, onRemove, onAddLens }: SeatDialogProps) {
  const id = useId();
  const roomy = useMediaQuery(MD, true);
  const returnFocus = useReturnFocus();
  const [draft, setDraft] = useState(seat);
  const { texts, lens } = draft;
  const change = (next: MemberTexts) => setDraft({ ...draft, texts: backToClaude(texts, next, stored) });
  const others = seats.flatMap((s, i) => (i === at ? [] : [{ at: i, seat: s }]));
  const advice = adviceOn(draft, others, fleet.factoryModel);
  const incomplete = seatMissing(texts) !== undefined;
  const adding = at === undefined;
  const title = adding ? "Add review seat" : `Edit seat ${ordinal(at)}`;
  const words = adding ? `${nextSeat(seats.length)} adds another independent review without blocking the PR.` : "Each seat reviews the pull request on its own.";
  const shown = allLenses(lenses);
  const choices = shown.some((l) => l.lens === lens) ? shown : [lensNamed(lens, lenses), ...shown];
  const pick = { fleet, texts, disabled, onChange: change };
  const { state, machines, factoryEffort } = fleet;
  const accounts = (
    <Link
      to="/settings/$category"
      params={{ category: "accounts" }}
      className={roomy ? `-mt-px mr-0.5 flex items-center gap-2.5 rounded-sm text-[12px] font-semibold text-(--set-accent-text) ${focusRing}` : `mt-6 flex h-[54px] shrink-0 items-center justify-between rounded-xl px-4 text-[15px] text-(--set-text) ${card} ${focusRing}`}
    >
      {roomy ? (
        <>
          <span className="min-w-[77px]">AI accounts</span>
          <ArrowUpRightIcon className="-mt-0.5" />
        </>
      ) : (
        <>
          Manage AI accounts
          <ChevronRightIcon className="text-(--set-muted)" />
        </>
      )}
    </Link>
  );
  return (
    <Dialog.Root open onOpenChange={(open) => !open && !disabled && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="absolute inset-0 z-50 bg-(--set-backdrop)" />
        <BackTo value="Council Review Gate">
          <Shell {...returnFocus} data-testid="seat-dialog" look="compact" width="md:w-[564px] md:rounded-[15px]!" title={title} words={<span className="md:relative md:-top-0.5">{words}</span>}>
            <div className="flex min-h-0 grow flex-col overflow-y-auto max-md:px-4 max-md:pb-6 md:mt-[21px] md:border-t md:border-(--set-border)">
              <div className="flex flex-col md:px-[26px]">
                <div className="mt-5 flex items-center justify-between">
                  <span id={`${id}-lens`} className="text-[14px] leading-[17px] font-semibold text-(--set-text) max-md:ml-0.5 max-md:text-[17px] max-md:font-normal">
                    Review lens
                  </span>
                  <button type="button" disabled={disabled} onClick={() => onAddLens(draft)} className={`rounded-sm text-[13px] leading-4 font-semibold text-(--set-accent-text) md:relative md:-top-px md:min-w-[82px] md:text-left disabled:opacity-50 ${focusRing}`}>
                    + Add lens
                  </button>
                </div>
                <div role="radiogroup" aria-labelledby={`${id}-lens`} className="mt-[13px] flex flex-col gap-[7px]">
                  {choices.map((choice) => {
                    const chosen = choice.lens === lens;
                    return (
                      <label
                        key={choice.lens}
                        className={`relative flex min-h-[58px] flex-col rounded-lg pt-[9px] pr-3.5 pb-[11px] pl-11 outline-1 outline-offset-[-0.5px] outline-solid has-focus-visible:outline-2 ${chosen ? "bg-(--set-accent-wash) outline-(--set-accent-line)" : "bg-(--set-card) outline-(--set-border)"}`}
                      >
                        <input type="radio" name={`${id}-lens`} value={choice.lens} checked={chosen} disabled={disabled} aria-describedby={`${id}-${choice.lens}`} onChange={() => setDraft({ ...draft, lens: choice.lens })} className="absolute inset-0 z-10 m-0 size-full cursor-pointer appearance-none outline-none" />
                        <span aria-hidden="true" className={`absolute top-[21px] left-3.5 flex size-4 items-center justify-center rounded-full border-[1.5px] ${chosen ? "border-(--set-accent-text)" : "border-(--set-dim)"}`}>
                          {chosen && <span className="size-2 rounded-full bg-(--set-accent-text)" />}
                        </span>
                        <span className="text-[13px] leading-4 font-semibold text-(--set-text)">{choice.label}</span>
                        <span id={`${id}-${choice.lens}`} className="mt-[5px] text-[12px] leading-[15px] font-medium text-(--set-muted)">
                          {choice.lens === "intent" ? INTENT_CARD : choice.help}
                        </span>
                      </label>
                    );
                  })}
                </div>
                <div className="mt-6 flex items-center justify-between">
                  <span id={`${id}-agent`} className={heading}>
                    Agent
                  </span>
                  {roomy && accounts}
                </div>
                <div className="mt-1.5 max-md:mt-[7px]">
                  <AgentField texts={texts} disabled={disabled} onChange={change} member="dialog" aria-labelledby={`${id}-agent`} />
                  <RunsOn {...{ texts, state, machines }} className="mt-[5px] text-[12px] leading-[15px] max-md:ml-0.5" />
                </div>
                <div className="mt-[7px] grid grid-cols-1 gap-5 max-md:mt-4 max-md:gap-4 md:grid-cols-2">
                  <div className="flex min-w-0 flex-col gap-[9px] max-md:gap-[7px]">
                    <span id={`${id}-model`} className={`truncate ${heading}`}>
                      Model on {providerLabel(texts.provider)}
                    </span>
                    <ModelPick {...pick} labelledBy={`${id}-model`} />
                  </div>
                  <div className="flex min-w-0 flex-col gap-[9px] max-md:gap-[7px]">
                    <span id={`${id}-effort`} className={heading}>
                      Effort
                    </span>
                    <EffortField {...{ texts, state, machines, factoryEffort, disabled }} onChange={change} member="dialog" aria-labelledby={`${id}-effort`} />
                  </div>
                </div>
                <p role="status" data-testid="seat-advice" className="mt-[21px] flex min-h-10 gap-3 text-[13px] leading-[19px] text-(--set-muted)">
                  {advice && (
                    <>
                      {advice.warn ? <SeatWarnIcon className="mt-1 shrink-0 text-(--set-warn)" /> : <SeatInfoIcon className="mt-1 shrink-0" />}
                      <span className="max-w-[461px]">{advice.text}</span>
                    </>
                  )}
                </p>
                {problem && <Alert className="mt-3">{problem}</Alert>}
                {!roomy && accounts}
              </div>
              <div className="mt-auto md:-mt-[13px] md:pb-0.5">
                <Foot look="compact">
                  <p className="mr-auto pt-0.5 text-[12px] leading-[15px] font-medium text-(--set-muted) max-md:mb-3 max-md:w-full">Save the gate to apply this change.</p>
                  {onRemove && (
                    <button type="button" disabled={disabled} onClick={onRemove} className={`rounded-md text-[13px] font-semibold text-(--set-err) disabled:opacity-50 max-md:px-2 ${focusRing}`}>
                      Remove seat
                    </button>
                  )}
                  <Dialog.Close disabled={disabled} className={`${compactCancelButton} md:-mr-px md:min-w-[86px]!`}>
                    Cancel
                  </Dialog.Close>
                  <button type="button" disabled={disabled || incomplete} onClick={() => onApply(draft)} className={`${compactPrimaryButton} md:w-[104px] md:min-w-0! md:px-0! ${incomplete ? `bg-(--set-raised)! text-(--set-muted)! opacity-100! ${outlined}` : ""}`}>
                    {adding ? "Add seat" : "Done"}
                  </button>
                </Foot>
              </div>
            </div>
          </Shell>
        </BackTo>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
