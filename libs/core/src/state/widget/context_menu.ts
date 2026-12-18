/** Per-opening lifecycle envelope; application callback metadata stays intact. */
export function wrapContextMenuMeta(meta: unknown, sessionId: string): unknown {
  return { __naiPopupSession: sessionId, value: meta ?? null };
}

export function contextMenuSessionId(meta: unknown): string | null {
  if (!meta || typeof meta !== "object" || Array.isArray(meta)) return null;
  const id = (meta as Record<string, unknown>).__naiPopupSession;
  return typeof id === "string" && id.length > 0 ? id : null;
}

export function contextMenuCallbackMeta(meta: unknown): unknown {
  return contextMenuSessionId(meta) ? (meta as Record<string, unknown>).value : meta;
}
