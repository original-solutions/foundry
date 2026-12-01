export const ITEM = /^(?:[-*•]|\d+[.)])\s+/u;

export function listOf(task: string): string[] | undefined {
  const items: string[] = [];
  for (const line of task.split("\n")) {
    if (line.trim() === "") continue;
    const text = line.trim().replace(ITEM, "");
    if (text !== line.trim()) items.push(text);
    else if (/^\s/u.test(line) && items.length > 0) items[items.length - 1] += `\n${text}`;
    else return undefined;
  }
  return items.length >= 2 ? items : undefined;
}
