/** Pieces shared by the tabs of `/admin/security/keys` (task 9.4). */
import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { FileUpload } from "@indentia/ui/components/file-upload";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@indentia/ui/primitives/alert-dialog";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { certificates, gpgKey, keyPairs, trustedKeys } from "../api";
import { useI18n } from "../i18n/i18n";
import { message } from "../settings/shared";
import type { MessageKey } from "../i18n/messages";
import { expiryOf, MAX_KEY_FILE_BYTES, readKeyFile, toDate, type Expiry } from "./keysModel";

/** Everything on the page; `pairs` shares its key with the release bundle wizard's signing key list. */
export const keyQueries = {
  all: ["security"] as const,
  gpg: () => queryOptions({ queryKey: ["security", "gpg-public"], queryFn: ({ signal }) => gpgKey.publicKey(signal) }),
  pairs: () => queryOptions({ queryKey: ["security", "keypairs"], queryFn: ({ signal }) => keyPairs.list(signal) }),
  trusted: () => queryOptions({ queryKey: ["security", "trusted-keys"], queryFn: ({ signal }) => trustedKeys.list(signal) }),
  certificates: () => queryOptions({ queryKey: ["security", "certificates"], queryFn: ({ signal }) => certificates.list(signal) }),
};

/** A mutation that reads the page's lists again when it succeeds. */
export function useKeysMutation<V, R = unknown>(fn: (vars: V) => Promise<R>, onDone?: (vars: V, result: R) => void) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSuccess: async (r, vars) => {
      await client.invalidateQueries({ queryKey: keyQueries.all });
      onDone?.(vars, r);
    },
  });
}

/** Dates as the user's locale writes them; `–` when absent. */
export function useDate() {
  const { locale } = useI18n();
  return (v: string | number | undefined | null) => toDate(v)?.toLocaleDateString(locale === "nl" ? "nl-NL" : "en-GB", { dateStyle: "medium" }) ?? "–";
}

const EXPIRY: Record<Expiry, { variant: "critical" | "warning" | "success" | "neutral"; key: MessageKey }> = {
  expired: { variant: "critical", key: "keys.expiry.expired" },
  soon: { variant: "warning", key: "keys.expiry.soon" },
  valid: { variant: "success", key: "keys.expiry.valid" },
  unknown: { variant: "neutral", key: "keys.expiry.unknown" },
};

/** End of validity with its state: Expired, Expires soon, Valid. */
export function ExpiryCell({ until, now = new Date() }: { until: string | number | undefined; now?: Date }) {
  const { t } = useI18n();
  const date = useDate();
  const e = EXPIRY[expiryOf(until, now)];
  return (
    <span className="flex flex-wrap items-center gap-2">
      <span className="text-sm">{date(until)}</span>
      <StatusBadge variant={e.variant} textCase="normal">
        {t(e.key)}
      </StatusBadge>
    </span>
  );
}

/**
 * Pasted or dropped key material: a monospace text area plus a drop zone
 * that reads an armored or PEM file into it.
 */
export function MaterialField({
  id,
  label,
  value,
  onChange,
  hint,
  error,
  placeholder,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (v: string) => void;
  hint?: string;
  error?: string;
  placeholder?: string;
}) {
  const { t } = useI18n();
  const described = [error ? `${id}-err` : hint ? `${id}-hint` : ""].filter(Boolean).join(" ") || undefined;
  return (
    <Field data-invalid={!!error}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Textarea
        id={id}
        value={value}
        rows={6}
        spellCheck={false}
        placeholder={placeholder}
        className="font-mono text-xs"
        aria-invalid={error ? true : undefined}
        aria-describedby={described}
        onChange={(e) => onChange(e.target.value)}
      />
      {error ? <FieldError id={`${id}-err`}>{error}</FieldError> : hint ? <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription> : null}
      <FileUpload
        onUpload={async (file) => {
          try {
            onChange(await readKeyFile(file));
          } catch (e) {
            throw new Error(t(e instanceof RangeError ? "keys.file.tooLarge" : "keys.file.notArmored", { max: MAX_KEY_FILE_BYTES / 1024 }));
          }
        }}
        accept={{ "application/x-pem-file": [".pem", ".crt", ".cer", ".key", ".asc", ".gpg", ".pub", ".txt"] }}
        multiple={false}
        removable={false}
        label={t("keys.file.drop", { field: label })}
        hint={t("keys.file.hint", { max: MAX_KEY_FILE_BYTES / 1024 })}
        labels={{ pending: t("keys.file.pending"), uploading: t("keys.file.reading"), done: t("keys.file.done"), error: t("keys.file.error") }}
      />
    </Field>
  );
}

/** Confirmed delete of one item; the server's refusal stays in the dialog. */
export function ConfirmRemove({
  target,
  title,
  description,
  mutation,
  onClose,
  confirmLabel,
  destructive = true,
}: {
  target: string | undefined;
  title: string;
  description: string;
  mutation: { isPending: boolean; isError: boolean; error: unknown; mutate: (v: string) => void };
  onClose: () => void;
  /** Label of the confirming button; "Delete" when left out. */
  confirmLabel?: string;
  destructive?: boolean;
}) {
  const { t } = useI18n();
  return (
    <AlertDialog open={target !== undefined} onOpenChange={(o) => !o && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        {mutation.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(mutation.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant={destructive ? "destructive" : "default"}
            disabled={mutation.isPending}
            onClick={(e) => {
              e.preventDefault();
              if (target !== undefined && !mutation.isPending) mutation.mutate(target);
            }}
          >
            {confirmLabel ?? t("keys.remove")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
