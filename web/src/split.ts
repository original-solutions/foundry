export interface Split {
  left: string;
  right: string;
}

export function beside(split: Split | undefined, focused: string, other: string): Split {
  if (split?.right === focused) return { left: other, right: focused };
  return { left: focused, right: other };
}

export function follow(split: Split | undefined, from: string | undefined, to: string | undefined): Split | undefined {
  if (!split || !to) return undefined;
  if (to === split.left || to === split.right) return split;
  if (from === split.left) return { left: to, right: split.right };
  if (from === split.right) return { left: split.left, right: to };
  return undefined;
}
