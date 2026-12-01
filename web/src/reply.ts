import { socketUrl } from "./socket";

export function reply(id: string, text: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(socketUrl(`/api/terminals/${id}`));
    socket.binaryType = "arraybuffer";
    const bytes = new TextEncoder();
    socket.onopen = () => {
      socket.send(bytes.encode(`\x1b[200~${text}\x1b[201~`));
      socket.send(bytes.encode("\r"));
      socket.close(1000);
      resolve();
    };
    socket.onclose = (event) => reject(new Error(event.reason || "the terminal closed"));
  });
}
