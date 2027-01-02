import { browserZone, slotText } from "./scheduleApi";

const INSTANT = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z/g;
const dated = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

export function localTimes(text: string, zone = browserZone()): string {
  return text.replace(INSTANT, (instant) => {
    const ms = Date.parse(instant);
    return Number.isNaN(ms) ? instant : slotText(ms, zone);
  });
}

export function dateOf(at: string): string {
  const ms = Date.parse(at);
  return Number.isNaN(ms) ? at : dated.format(ms);
}
