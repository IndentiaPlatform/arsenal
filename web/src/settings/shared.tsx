/** Small pieces shared by the settings pages (task 3.8, 9.1, 9.5). */
import { Button } from "@indentia/ui/primitives/button";
import { useI18n } from "../i18n/i18n";

export const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Polite status line for results (the library has no toast trigger, see UI-GAPS.md). */
export function StatusLine({ text }: { text: string }) {
  return (
    <p role="status" className="text-sm text-muted-foreground empty:hidden">
      {text}
    </p>
  );
}

/**
 * The dirty-state bar of a settings form: stays in view while there are
 * changes, with a status line, Discard and the form's submit button.
 */
export function SaveBar({
  label,
  status,
  dirty,
  pending,
  saveLabel,
  onDiscard,
}: {
  label: string;
  status: string;
  dirty: boolean;
  pending: boolean;
  saveLabel: string;
  onDiscard: () => void;
}) {
  const { t } = useI18n();
  return (
    <div
      role="group"
      aria-label={label}
      className="sticky bottom-0 z-10 -mx-1 flex flex-wrap items-center justify-end gap-2 rounded-md border bg-background/95 px-3 py-2 shadow-sm backdrop-blur"
    >
      <div className="mr-auto">
        <StatusLine text={pending ? t("settings.saving") : status} />
      </div>
      <Button type="button" variant="ghost" disabled={!dirty || pending} onClick={onDiscard}>
        {t("settings.discard")}
      </Button>
      <Button type="submit" disabled={!dirty || pending}>
        {saveLabel}
      </Button>
    </div>
  );
}
