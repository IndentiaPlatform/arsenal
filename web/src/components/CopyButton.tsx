import { Copy } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@indentia/ui/primitives/button";
import { useI18n } from "../i18n/i18n";

/** Icon button that copies `text`, with a short "Copied" status next to it. */
export function CopyButton({ text, label, copiedLabel }: { text: string; label: string; copiedLabel?: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(id);
  }, [copied]);
  return (
    <span className="flex items-center gap-1">
      <span role="status" className="text-[11px] text-muted-foreground">
        {copied ? (copiedLabel ?? t("common.copied")) : ""}
      </span>
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={label}
        title={label}
        onClick={() => {
          void navigator.clipboard?.writeText(text).then(() => setCopied(true));
        }}
      >
        <Copy aria-hidden="true" />
      </Button>
    </span>
  );
}
