export function socketUrl(path: string): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${location.host}${path}`;
}

export class Backoff {
  private wait = 500;

  next(): number {
    const wait = this.wait;
    this.wait = Math.min(wait * 2, 5000);
    return wait;
  }

  reset() {
    this.wait = 500;
  }
}
