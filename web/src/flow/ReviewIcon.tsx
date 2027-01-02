import { LucideLoader } from "./icons";
import type { FlowReview } from "./review";
import { LucideCheck, LucideCircleAlert } from "./reviewIcons";

export function ReviewIcon({ review, className }: { review: FlowReview; className: string }) {
  const look = `shrink-0 ${className}`;
  if (review.state === "running") return <LucideLoader className={`${look} flow-activity-spin flow-warn-icon`} />;
  if (review.state === "incomplete" || review.open > 0) return <LucideCircleAlert className={`${look} flow-warn-icon`} />;
  return <LucideCheck className={`${look} flow-ok-icon`} />;
}
