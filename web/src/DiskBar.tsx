import { diskParts, diskSize, NOT_KNOWN } from "./diskStorage";
import type { Measured } from "./generated/rest";

export function DiskBar({ measured }: { measured: Measured }) {
  const parts = diskParts(measured);
  const drawn = parts.filter((p) => p.bytes !== null && p.bytes > 0);
  return (
    <div className="flex flex-col gap-2">
      {measured.other !== null && (
        <div role="img" aria-label="Disk by what fills it" className="flex h-3 gap-0.5 overflow-hidden rounded">
          {drawn.map(({ name, bytes, fill }) => (
            <span key={name} title={`${name}: ${diskSize(bytes!)}`} className={`min-w-0.5 basis-0 ${fill}`} style={{ flexGrow: bytes! / 1e9 }} />
          ))}
        </div>
      )}
      <ul aria-label="What fills the disk" className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
        {parts.map(({ name, bytes, fill }) => (
          <li key={name} className="flex items-center gap-1.5">
            <span aria-hidden="true" className={`size-2.5 shrink-0 rounded-sm border border-neutral-600 ${fill}`} />
            <span className="text-neutral-400">{name}</span>
            <span className="font-medium text-neutral-100 tabular-nums">{bytes === null ? NOT_KNOWN : diskSize(bytes)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
