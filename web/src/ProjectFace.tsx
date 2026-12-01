import { useContext, type CSSProperties } from "react";
import { faceOf, Faces } from "./face";

export function ProjectFace({ project, title = project, className = "size-4 text-[8px]" }: { project: string; title?: string; className?: string }) {
  const face = faceOf(project, useContext(Faces));
  return (
    <span
      aria-hidden="true"
      title={title}
      style={{ "--hue": face.hue } as CSSProperties}
      className={`project-face grid shrink-0 place-items-center rounded-[4px] font-sans leading-none font-semibold tracking-tight ${className}`}
    >
      {face.letters}
    </span>
  );
}
