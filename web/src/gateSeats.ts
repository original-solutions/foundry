import { providerLabel } from "./accounts";
import type { AccountRecord, AddedLens, CouncilLens, CouncilSeat } from "./generated/wire";
import { memberMissing, memberName, memberSent, memberTexts, ordinal, type MemberTexts } from "./memberFields";
import type { SeatSent } from "./councilSave";
import { councilLenses, lensNamed, type SeatRow } from "./settingSpots";

export interface SeatDraft {
  from?: number;
  lens: CouncilLens;
  texts: MemberTexts;
}

const seatTexts = ({ seat }: SeatRow): MemberTexts => memberTexts(seat ?? {});

export const draftsOf = (rows: SeatRow[]): SeatDraft[] => rows.map((row, from) => ({ from, lens: row.lens, texts: seatTexts(row) }));

const sameTexts = (a: MemberTexts, b: MemberTexts) => a.provider === b.provider && a.account === b.account && a.model === b.model && a.effort === b.effort;

const unchanged = (draft: SeatDraft, row: SeatRow | undefined) => row !== undefined && sameTexts(draft.texts, seatTexts(row));

export function backToClaude(before: MemberTexts, next: MemberTexts, stored: CouncilSeat | undefined): MemberTexts {
  if (next.provider !== "claude" || before.provider === "claude") return next;
  return { ...next, model: next.model || (stored?.model ?? ""), effort: next.effort || (stored?.effort ?? "") };
}

export function seatsSent(seats: SeatDraft[], rows: SeatRow[]): ({ lens: CouncilLens } & SeatSent)[] {
  return seats.map((draft) => {
    const row = draft.from === undefined ? undefined : rows[draft.from];
    const stored: CouncilSeat = row?.seat ?? {};
    if (!unchanged(draft, row)) {
      const beside = draft.texts.provider === "claude" ? {} : { ...(stored.model && { model: stored.model }), ...(stored.effort && { effort: stored.effort }) };
      return { ...beside, ...memberSent(draft.texts), lens: draft.lens };
    }
    return { ...stored, account: stored.account ?? "", lens: draft.lens };
  });
}

const named = (word: string) => `${/^[aeiou]/i.test(word) ? "an" : "a"} ${word}`;

export function seatChanges(seats: SeatDraft[], rows: SeatRow[], lenses: AddedLens[] | undefined, records: AccountRecord[] | undefined): string[] {
  const label = (lens: CouncilLens) => lensNamed(lens, lenses).label;
  const removed = rows.flatMap((row, at) => (seats.some((s) => s.from === at) ? [] : [`Removed seat ${ordinal(at)} (${label(row.lens)}).`]));
  const edited = seats.flatMap((draft, at) => {
    if (draft.from === undefined) return [`Added ${named(label(draft.lens))} seat using ${memberName(draft.texts, records)} and ${draft.texts.model || "the factory’s model"}.`];
    const row = rows[draft.from]!;
    return row.lens === draft.lens && unchanged(draft, row) ? [] : [`Changed seat ${ordinal(at)} (${label(draft.lens)}).`];
  });
  return [...removed, ...edited];
}

export function seatsNow(base: SeatRow[], rows: SeatRow[], lenses: AddedLens[] | undefined, records: AccountRecord[] | undefined): string[] {
  const same = (a: SeatRow, b: SeatRow | undefined) => b !== undefined && a.lens === b.lens && sameTexts(seatTexts(a), seatTexts(b));
  const aligned = base.length === rows.length && rows.every((row, at) => row.lens === base[at]!.lens);
  const held = [...base];
  return rows.flatMap((row, at) => {
    const match = aligned ? -1 : held.findIndex((seat) => same(row, seat));
    if (match >= 0) held.splice(match, 1);
    if (match >= 0 || (aligned && same(row, base[at]))) return [];
    const texts = seatTexts(row);
    const effort = texts.effort || (texts.provider === "claude" ? "the factory’s effort" : "");
    const runs = [memberName(texts, records), texts.model || "the factory’s model", effort].filter(Boolean).join(", ");
    return [`Seat ${ordinal(at)} is now ${lensNamed(row.lens, lenses).label} on ${runs}.`];
  });
}

const listed = new Intl.ListFormat("en-GB", { type: "conjunction" });
export const inWords = (names: string[]) => listed.format(names);

const CARDINALS = ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
const ORDINALS = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];

export function allSeats(count: number): string {
  if (count === 1) return "The seat";
  return count === 2 ? "Both seats" : `All ${CARDINALS[count] ?? count} seats`;
}

export function nextSeat(count: number): string {
  const word = ORDINALS[count];
  if (word) return `${named(word).replace(/^a/, "A")} seat`;
  return "Another seat";
}

export interface Diversity {
  one: boolean;
  title: string;
  text: string;
}

export function diversityOf(seats: SeatDraft[], lenses: AddedLens[] | undefined): Diversity | undefined {
  if (seats.length < 2) return undefined;
  const on = (held: SeatDraft[]) => [...new Set(held.map((s) => s.texts.provider))];
  const providers = on(seats);
  if (providers.length === 1) return { one: true, title: `All seats use ${providerLabel(providers[0]!)}`, text: "Another provider may catch issues these seats miss." };
  const shared = seats.map((s) => s.lens).find((lens) => on(seats.filter((s) => s.lens === lens)).length > 1);
  const text = shared === undefined ? "Each provider checks a different question." : `${inWords(on(seats.filter((s) => s.lens === shared)).map(providerLabel))} review ${lensNamed(shared, lenses).label.toLowerCase()} independently.`;
  return { one: false, title: `${providers.length} providers across ${seats.length} seats`, text };
}

export const seatMissing = (texts: MemberTexts) => memberMissing(texts, "seat");

export const isBuiltIn = (lens: CouncilLens) => councilLenses.some((l) => l.lens === lens);

export const signedInOn = ({ provider, account }: Pick<MemberTexts, "provider" | "account">, records: AccountRecord[] | undefined): Set<string> =>
  new Set(account ? (records ?? []).filter((r) => r.provider === provider && r.identity === account && !r.removed).map((r) => r.owner) : []);
