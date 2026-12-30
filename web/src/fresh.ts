function bundleOf(doc: Document): string | null {
  const src = doc.querySelector<HTMLScriptElement>('script[type="module"][src]')?.getAttribute("src");
  return src ? new URL(src, window.location.href).pathname : null;
}

async function servedBundle(): Promise<string | null> {
  try {
    const response = await fetch("/", { cache: "no-store" });
    if (!response.ok) return null;
    return bundleOf(new DOMParser().parseFromString(await response.text(), "text/html"));
  } catch {
    return null;
  }
}

export async function reloadIfStale(reload: () => void = () => window.location.reload()): Promise<boolean> {
  const loaded = bundleOf(document);
  if (!loaded) return false;
  const served = await servedBundle();
  if (!served || served === loaded) return false;
  reload();
  return true;
}
