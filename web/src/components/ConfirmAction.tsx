import { useState } from "react";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogTitle, DialogDescription, DialogContent } from "@indentia/ui/primitives/dialog";
import { useI18n } from "../i18n/i18n";
import { ErrorState } from "./State";

export function ConfirmAction({
  label,
  subject,
  action,
  pending,
}: {
  label: string;
  subject: string;
  action: () => void;
  pending: boolean;
}) {
  const nl = useI18n().locale === "nl";
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        aria-label={label + " · " + subject}
        disabled={pending}
        onClick={() => setOpen(true)}
      >
        {label}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogTitle>{label}</DialogTitle>
          <DialogDescription className="break-all">{subject}</DialogDescription>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setOpen(false)}>
              {nl ? "Annuleren" : "Cancel"}
            </Button>
            <Button
              variant="destructive"
              disabled={pending}
              onClick={() => {
                setOpen(false);
                action();
              }}
            >
              {nl ? "Bevestigen" : "Confirm"}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
export function OperationErrors({ operations }: { operations: { error: unknown; reset: () => void }[] }) {
  const nl = useI18n().locale === "nl";
  return operations.map((op, i) =>
    op.error ? (
      <div key={i}>
        <ErrorState error={op.error} />
        <Button size="sm" variant="outline" onClick={op.reset}>
          {nl ? "Sluiten" : "Dismiss"}
        </Button>
      </div>
    ) : null,
  );
}
