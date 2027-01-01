import { Dialog } from "radix-ui";
import { useId, useState } from "react";
import { BackTo, compactCancelButton, compactPrimaryButton, focusRing, Foot, Shell } from "./AccountDialog";
import { UsersIcon } from "./councilIcons";
import type { SeatDraft } from "./gateSeats";
import { MD, useMediaQuery } from "./media";
import { memberName, ordinal } from "./memberFields";
import { Alert, card, type Fleet } from "./memberParts";
import { useReturnFocus } from "./Modal";
import type { Lens } from "./settingSpots";
import { ChevronRightIcon } from "./workflowIcons";

const label = "text-[13px] leading-4 font-semibold text-(--set-text) max-md:ml-0.5 max-md:font-normal max-md:text-(--set-muted)";
const field = `w-full rounded-md px-3 text-[14px] text-(--set-text) disabled:opacity-60 read-only:bg-(--set-raised) max-md:rounded-[9px] max-md:px-3.5 max-md:text-[15px] ${card} focus-visible:outline-(--set-accent-text)`;

interface LensDialogProps {
  lens?: Lens;
  builtIn: boolean;
  seats: SeatDraft[];
  fleet: Fleet;
  disabled: boolean;
  problem?: string;
  onEdit: () => void;
  onClose: () => void;
  onSubmit: (texts: { name: string; question: string }) => void;
  onRemove: () => void;
  onSeat: (at: number) => void;
  onAddSeat: () => void;
}

export function LensDialog({ lens, builtIn, seats, fleet, disabled, problem, onEdit, onClose, onSubmit, onRemove, onSeat, onAddSeat }: LensDialogProps) {
  const id = useId();
  const roomy = useMediaQuery(MD, true);
  const returnFocus = useReturnFocus();
  const [name, setName] = useState(lens?.label ?? "");
  const [question, setQuestion] = useState(lens?.help ?? "");
  const [asked, setAsked] = useState(false);
  const adding = lens === undefined;
  const missing = !name.trim() ? "Enter a name for this lens." : !question.trim() ? "Enter the question this lens asks." : undefined;
  const mine = adding ? [] : seats.flatMap((seat, at) => (seat.lens === lens.lens ? [{ seat, at }] : []));
  const title = adding ? "Add lens" : lens.label;
  const words = adding ? (roomy ? "Define the question each seat using this lens should answer." : "Define the question each reviewer using this lens should answer.") : builtIn ? "This lens comes with Council. Its name and question cannot be changed." : "Each seat using this lens answers this question.";
  const submit = () => {
    setAsked(true);
    if (!missing) onSubmit({ name: name.trim(), question: question.trim() });
  };
  const error = (asked && missing) || problem;
  return (
    <Dialog.Root open onOpenChange={(open) => !open && !disabled && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="absolute inset-0 z-50 bg-(--set-backdrop)" />
        <BackTo value="Council Review Gate">
          <Shell {...returnFocus} data-testid="lens-dialog" look="compact" width="md:w-[564px]" title={title} words={words}>
            <div className="flex min-h-0 grow flex-col overflow-y-auto max-md:px-4 max-md:pb-6">
              <div className="flex flex-col md:px-[26px]">
                {adding && (
                  <>
                    <label htmlFor={`${id}-name`} className={`mt-8 max-md:mt-[22px] ${label}`}>
                      Lens name
                    </label>
                    <input
                      id={`${id}-name`}
                      value={name}
                      maxLength={60}
                      disabled={disabled}
                      onChange={(event) => {
                        onEdit();
                        setName(event.target.value);
                      }}
                      className={`mt-[9px] h-10 pb-0.5 font-medium max-md:mt-[7px] max-md:h-[49px] max-md:font-normal ${field}`}
                    />
                  </>
                )}
                <label htmlFor={`${id}-question`} className={`${adding ? "mt-[25px] max-md:mt-4" : "mt-8 max-md:mt-[22px]"} ${label}`}>
                  Review question
                </label>
                <textarea
                  id={`${id}-question`}
                  value={question}
                  maxLength={2000}
                  disabled={disabled}
                  readOnly={builtIn}
                  onChange={(event) => {
                    onEdit();
                    setQuestion(event.target.value);
                  }}
                  className={`mt-[9px] h-[91px] resize-none py-3 leading-5 max-md:mt-[7px] max-md:h-[107px] max-md:leading-[21px] ${field}`}
                />
                {adding ? (
                  <p className="mt-[27px] flex gap-[11px] text-[13px] leading-[19px] text-(--set-muted) max-md:mt-4 max-md:text-[14px]">
                    <UsersIcon className="mt-[3px] shrink-0 text-(--set-accent-text) max-md:hidden" />
                    <span className="max-w-[461px]">{roomy ? "Assign one or more seats to use this lens in a review. The same seat configuration can be used with different lenses." : "Assign one or more seats to use this lens in a review. You can give different seats the same lens."}</span>
                  </p>
                ) : (
                  <section aria-labelledby={`${id}-seats`} className="mt-6">
                    <div className="flex items-baseline justify-between">
                      <h3 id={`${id}-seats`} className={label}>
                        Seats
                      </h3>
                      <button type="button" disabled={disabled} onClick={onAddSeat} className={`rounded-sm text-[13px] font-semibold text-(--set-accent-text) disabled:opacity-50 ${focusRing}`}>
                        + Add seat
                      </button>
                    </div>
                    {mine.length === 0 && <p className="mt-2.5 text-[13px] text-(--set-muted)">No seat uses this lens, so no review asks this question.</p>}
                    {mine.length > 0 && (
                      <ul className={`mt-2.5 overflow-hidden rounded-lg ${card}`}>
                        {mine.map(({ seat, at }) => (
                          <li key={at} className="border-t border-(--set-border) first:border-t-0">
                            <button type="button" disabled={disabled} onClick={() => onSeat(at)} className={`flex h-11 w-full items-center gap-3 px-3 text-left text-[13px] font-medium text-(--set-text) disabled:opacity-50 ${focusRing}`}>
                              <span className="font-semibold text-(--set-muted)">Seat {ordinal(at)}</span>
                              <span className="min-w-0 flex-1 truncate">{memberName(seat.texts, fleet.state.accounts)}</span>
                              <ChevronRightIcon className="shrink-0 text-(--set-muted)" />
                            </button>
                          </li>
                        ))}
                      </ul>
                    )}
                  </section>
                )}
                {error && <Alert className="mt-3">{error}</Alert>}
              </div>
              <div className="mt-auto md:-mt-[9px]">
                <Foot look="compact">
                  {!adding && !builtIn && (
                    <div className="mr-auto flex min-w-0 flex-col items-start">
                      <button type="button" disabled={disabled || mine.length > 0} onClick={onRemove} className={`rounded-md text-[13px] font-semibold text-(--set-err) disabled:opacity-50 ${focusRing}`}>
                        Remove lens
                      </button>
                      {mine.length > 0 && <span className="text-[12px] text-(--set-muted)">Change its seats first.</span>}
                    </div>
                  )}
                  <Dialog.Close disabled={disabled} className={compactCancelButton}>
                    {builtIn ? "Close" : "Cancel"}
                  </Dialog.Close>
                  {!builtIn && (
                    <button type="button" disabled={disabled} onClick={submit} className={compactPrimaryButton}>
                      {adding ? "Add lens" : "Save lens"}
                    </button>
                  )}
                </Foot>
              </div>
            </div>
          </Shell>
        </BackTo>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
