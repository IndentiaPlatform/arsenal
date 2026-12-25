/**
 * A removable `TagChip` in a list. `TagChip` names its remove button
 * "Remove {label}" in English; this sets our localised name on it after render
 * (see UI-GAPS.md, 4.2). Used for search criteria (4.2) and patterns (5.3).
 */
import { useEffect, useRef } from "react";
import { TagChip } from "@indentia/ui/ops/data";

export function LabelledTagChip({ label, removeLabel, onRemove }: { label: string; removeLabel: string; onRemove: () => void }) {
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    ref.current?.querySelector("button")?.setAttribute("aria-label", removeLabel);
  });
  return (
    <span ref={ref} role="listitem">
      <TagChip label={label} tone="slate" onRemove={onRemove} />
    </span>
  );
}
