export const ATTACHED_MAX = 6;

export function touched(attached: string[], id: string, pinned: string[] = [], max = ATTACHED_MAX): string[] {
  const order = [id, ...attached.filter((t) => t !== id)];
  let room = max - order.filter((t) => pinned.includes(t)).length;
  return order.filter((t) => pinned.includes(t) || room-- > 0);
}

export function withoutTab(tabs: string[], id: string): { tabs: string[]; next: string | undefined } {
  const at = tabs.indexOf(id);
  const rest = tabs.filter((t) => t !== id);
  return { tabs: rest, next: rest[Math.min(at, rest.length - 1)] };
}
