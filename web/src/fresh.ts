function bundleOf(doc: Document): string | null {
  const src = doc.querySelector<HTMLScriptElement>('script[type="module"][src]')?.getAttribute("src");
  return src ? new URL(src, window.location.href).pathname : null;
}

async function servedBundle(signal?: AbortSignal): Promise<string | null> {
  try {
    const response = await fetch("/", { cache: "no-store", signal });
    if (!response.ok) return null;
    return bundleOf(new DOMParser().parseFromString(await response.text(), "text/html"));
  } catch {
    return null;
  }
}

export async function reloadIfStale(reload: () => void = () => window.location.reload(), signal?: AbortSignal): Promise<boolean> {
  const loaded = bundleOf(document);
  if (!loaded) return false;
  const served = await servedBundle(signal);
  if (!served || served === loaded) return false;
  reload();
  return true;
}
