/** The key that opens or closes the Sessions list. */
export const sessionsKey = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? "⌘B" : "Ctrl B";
