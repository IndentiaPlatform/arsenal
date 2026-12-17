/** Form field helpers shared by the repository editors (tasks 3.2, 3.3). */
import type { ReactNode } from "react";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Switch } from "@indentia/ui/primitives/switch";
import { Textarea } from "@indentia/ui/primitives/textarea";
import type { RepositoryConfig } from "../api";

export type Setter = (patch: Partial<RepositoryConfig>) => void;

export function TextField({
  id,
  label,
  value,
  onChange,
  hint,
  error,
  type = "text",
  multiline,
  autoComplete,
  readOnly,
  disabled,
  inputMode,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (v: string) => void;
  hint?: string;
  error?: string;
  type?: string;
  multiline?: boolean;
  autoComplete?: string;
  readOnly?: boolean;
  disabled?: boolean;
  inputMode?: "numeric" | "url" | "text";
}) {
  const described = error ? `${id}-err` : hint ? `${id}-hint` : undefined;
  const common = {
    id,
    value,
    "aria-invalid": error ? true : undefined,
    "aria-describedby": described,
    disabled,
  };
  return (
    <Field data-invalid={!!error}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      {multiline ? (
        <Textarea {...common} rows={2} onChange={(e) => onChange(e.target.value)} />
      ) : (
        <Input {...common} type={type} autoComplete={autoComplete} readOnly={readOnly} inputMode={inputMode} onChange={(e) => onChange(e.target.value)} />
      )}
      {error ? <FieldError id={`${id}-err`}>{error}</FieldError> : hint ? <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription> : null}
    </Field>
  );
}

export function SwitchField({
  id,
  label,
  checked,
  onChange,
  hint,
  disabled,
}: {
  id: string;
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
  hint?: string;
  disabled?: boolean;
}) {
  return (
    <div className="flex items-start justify-between gap-4 py-1">
      <div className="flex flex-col gap-0.5">
        <label htmlFor={id} className="text-sm font-medium">
          {label}
        </label>
        {hint ? (
          <span id={`${id}-hint`} className="text-xs text-muted-foreground">
            {hint}
          </span>
        ) : null}
      </div>
      <Switch id={id} checked={checked} disabled={disabled} onCheckedChange={onChange} aria-describedby={hint ? `${id}-hint` : undefined} />
    </div>
  );
}

/** Whole numbers are stored as numbers; anything else stays text so validation can flag it. */
export const numberValue = (raw: string): number | string => (/^\d+$/.test(raw.trim()) ? Number(raw.trim()) : raw);

export function Sections({ children }: { children: ReactNode }) {
  return <div className="flex flex-col gap-4">{children}</div>;
}
