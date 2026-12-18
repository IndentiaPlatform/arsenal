import { useState, type ReactNode } from "react";
import { useQueryClient, useMutation } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@indentia/ui/primitives/dialog";
import { Table, TableHeader, TableHead, TableBody, TableCell, TableRow } from "@indentia/ui/primitives/table";
import { Badge } from "@indentia/ui/primitives/badge";
import { ApiError } from "../api/http";
import { containers, type Command, type Organization, type Repository, type Catalog } from "../api/containers";
import { useI18n } from "../i18n/i18n";
import { CopyButton } from "../components/CopyButton";
export const useNL = () => useI18n().locale === "nl";
export const bytes = (n: number) =>
  Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 2 }).format(n) + " B";
export const stamp = (n: number) => new Date(n).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
export const short = (d: string) => d.slice(7, 19);
export const base = (org: string, repo: string) => "/containers/" + org + "/" + repo;
export const field = (data: FormData, key: string) => String(data.get(key) ?? "").trim();
export const namePattern = "[a-z0-9]([a-z0-9._\\-]{0,98}[a-z0-9])?";
export const tagPattern = "[A-Za-z0-9_][A-Za-z0-9._\\-]{0,127}";
export const row = (org: Organization, name: string) => ({ org: org.name, repo: name, version: org.version });
export type Scope = { org: Organization; name: string; repo: Repository; data: Catalog };
export function Commands({ value }: { value: string }) {
  const nl = useNL();
  return (
    <div className="cr-command">
      <code>{value}</code>
      <CopyButton text={value} label={nl ? "Kopiëren" : "Copy"} />
    </div>
  );
}
export function Grid({ headers, rows, empty }: { headers: string[]; rows: ReactNode[][]; empty?: string }) {
  const nl = useNL();
  return (
    <div className="ar-box cr-grid">
      <Table>
        <TableHeader>
          <TableRow>
            {headers.map((h, i) => (
              <TableHead key={i}>{h}</TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.length ? (
            rows.map((r, i) => (
              <TableRow key={i}>
                {r.map((v, j) => (
                  <TableCell key={j} data-label={headers[j]}>
                    {v}
                  </TableCell>
                ))}
              </TableRow>
            ))
          ) : (
            <TableRow>
              <TableCell colSpan={headers.length}>
                <span className="ar-caption">{empty ?? (nl ? "Geen resultaten" : "No results")}</span>
              </TableCell>
            </TableRow>
          )}
        </TableBody>
      </Table>
    </div>
  );
}
export function Select({
  label,
  name,
  options,
  value,
  onChange,
  initial,
}: {
  label: string;
  name?: string;
  options: [string, string][];
  value?: string;
  onChange?: (v: string) => void;
  initial?: string;
}) {
  return (
    <NativeSelect
      aria-label={label}
      name={name}
      value={value}
      defaultValue={initial}
      onChange={onChange ? (e) => onChange(e.target.value) : undefined}
    >
      {options.map(([k, v]) => (
        <NativeSelectOption key={k} value={k}>
          {v}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}
export function Search({ label, value, set }: { label: string; value: string; set: (s: string) => void }) {
  return (
    <Input type="search" aria-label={label} placeholder={label} value={value} onChange={(e) => set(e.target.value)} />
  );
}
export function useAction() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: containers.update,
    retry: false,
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ["containers"] });
    },
    onError: (e) => {
      if (e instanceof ApiError && e.status === 409) void qc.invalidateQueries({ queryKey: ["containers"] });
    },
  });
}
export function Failure({ error }: { error: unknown }) {
  const nl = useNL();
  if (!error) return null;
  const msg =
    error instanceof ApiError
      ? (
          {
            400: nl ? "Controleer de invoer." : "Check the input.",
            403: nl ? "Geen toegang of alleen-lezen." : "Access denied or repository is read-only.",
            404: nl ? "Account, tag of image niet gevonden." : "Account, tag or image not found.",
            409: nl
              ? "Naam in gebruik, tag beschermd of gegevens gewijzigd. Controleer en probeer opnieuw."
              : "Name in use, tag protected or data changed. Review and retry.",
            507: nl ? "Opslagquotum overschreden." : "Storage quota exceeded.",
          } as Record<number, string>
        )[error.status]
      : undefined;
  return <p role="alert">{msg ?? (nl ? "Actie mislukt. Probeer opnieuw." : "Action failed. Try again.")}</p>;
}
export function Action({
  label,
  subject,
  submit,
  children,
  body,
  after,
  danger,
  primary,
}: {
  label: ReactNode;
  subject: string;
  submit?: string;
  children?: ReactNode;
  body: Command | ((f: FormData) => Command);
  after?: (c: Command) => void;
  danger?: boolean;
  primary?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const op = useAction();
  const nl = useNL();
  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!op.isPending) {
          op.reset();
          setOpen(v);
        }
      }}
    >
      <DialogTrigger asChild>
        <Button size="sm" variant={primary ? "default" : "outline"}>
          {label}
        </Button>
      </DialogTrigger>
      <DialogContent className="cr-dialog">
        <DialogTitle>{label}</DialogTitle>
        <DialogDescription className="break-all">{subject}</DialogDescription>
        <form
          className="ar-form"
          onSubmit={(e) => {
            e.preventDefault();
            const c = typeof body === "function" ? body(new FormData(e.currentTarget)) : body;
            op.mutate(c, {
              onSuccess: () => {
                setOpen(false);
                after?.(c);
              },
            });
          }}
        >
          {children}
          <Failure error={op.error} />
          <div className="cr-controls justify-end">
            <Button type="button" variant="outline" disabled={op.isPending} onClick={() => setOpen(false)}>
              {nl ? "Annuleren" : "Cancel"}
            </Button>
            <Button disabled={op.isPending} type="submit" variant={danger ? "destructive" : "default"}>
              {submit ?? (danger ? (nl ? "Bevestigen" : "Confirm") : nl ? "Opslaan" : "Save")}
            </Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
export function Visibility({ r }: { r: Repository }) {
  const nl = useNL();
  return (
    <span className="cr-controls">
      <Badge variant="secondary">{r.internal ? (nl ? "Intern" : "Internal") : nl ? "Privé" : "Private"}</Badge>
      {r.readOnly && <Badge variant="outline">{nl ? "Alleen-lezen" : "Read only"}</Badge>}
      {r.archived && <Badge variant="outline">{nl ? "Gearchiveerd" : "Archived"}</Badge>}
    </span>
  );
}
