/**
 * A list of names as removable `Badge` chips plus an `Input` that adds a name
 * on Enter or the add button. Used for a user's groups (task 5.1) and a
 * group's members (task 5.2): a `Combobox` cannot be used inside the drawer
 * (see UI-GAPS, task 2.5). With `tags`, the values show as `TagChip`s
 * (permission targets and patterns, task 5.3).
 */
import { Plus, X } from "lucide-react";
import { useState } from "react";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { addGroup as addName } from "../users/model";
import { LabelledTagChip } from "./LabelledTagChip";

export function NameChipsField({
  id,
  label,
  names,
  onChange,
  noneText,
  addLabel,
  removeLabel,
  hint,
  tags = false,
  invalid,
}: {
  id: string;
  label: string;
  names: string[];
  onChange: (names: string[]) => void;
  noneText: string;
  addLabel: string;
  removeLabel: (name: string) => string;
  hint: string;
  tags?: boolean;
  /** Error text shown under the field; marks the input invalid. */
  invalid?: string;
}) {
  const [value, setValue] = useState("");
  const add = () => {
    onChange(addName(names, value));
    setValue("");
  };
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      {names.length && tags ? (
        <div role="list" aria-label={label} className="flex flex-wrap gap-1">
          {names.map((n) => (
            <LabelledTagChip key={n} label={n} removeLabel={removeLabel(n)} onRemove={() => onChange(names.filter((x) => x !== n))} />
          ))}
        </div>
      ) : names.length ? (
        <ul aria-label={label} className="flex flex-wrap gap-1">
          {names.map((n) => (
            <li key={n}>
              <Badge variant="secondary" className="gap-1 pr-0.5">
                {n}
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className="size-5"
                  aria-label={removeLabel(n)}
                  onClick={() => onChange(names.filter((x) => x !== n))}
                >
                  <X aria-hidden="true" />
                </Button>
              </Badge>
            </li>
          ))}
        </ul>
      ) : (
        <p className="text-sm text-muted-foreground">{noneText}</p>
      )}
      <div className="flex gap-2">
        <Input
          id={id}
          value={value}
          aria-describedby={invalid ? `${id}-hint ${id}-error` : `${id}-hint`}
          aria-invalid={invalid ? true : undefined}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add();
            }
          }}
        />
        <Button type="button" variant="outline" onClick={add} disabled={!value.trim()}>
          <Plus aria-hidden="true" />
          {addLabel}
        </Button>
      </div>
      <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription>
      {invalid ? <FieldError id={`${id}-error`}>{invalid}</FieldError> : null}
    </Field>
  );
}
