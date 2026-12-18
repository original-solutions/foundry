export function cssBlocks(source: string, selector: string): string[] {
  const found: string[] = [];
  let at = source.indexOf(selector);
  while (at >= 0) {
    const open = source.indexOf("{", at);
    const close = source.indexOf("}", open);
    found.push(source.slice(open + 1, close));
    at = source.indexOf(selector, close);
  }
  return found;
}

export function cssDeclarations(block: string): Map<string, string> {
  return new Map([...block.matchAll(/([-a-z0-9]+)\s*:\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}
