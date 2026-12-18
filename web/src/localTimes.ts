import { browserZone, slotText } from "./scheduleApi";

const INSTANT = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z/g;

export function localTimes(text: string, zone = browserZone()): string {
  return text.replace(INSTANT, (instant) => {
    const ms = Date.parse(instant);
    return Number.isNaN(ms) ? instant : slotText(ms, zone);
  });
}
