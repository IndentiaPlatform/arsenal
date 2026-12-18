import { useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Dialog, DialogContent, DialogTitle, DialogDescription } from "@indentia/ui/primitives/dialog";
import { governance } from "../api";
import { ErrorState } from "../components/State";
import { useI18n } from "../i18n/i18n";

export function Evaluation({ app, onComplete }: { app: string; onComplete: () => void }) {
  const nl = useI18n().locale === "nl";
  const [open, setOpen] = useState(false);
  const client = useQueryClient();
  const evaluate = useMutation({
    mutationFn: (body: Parameters<typeof governance.runEvaluation>[1]) => governance.runEvaluation(app, body),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: ["governance"] });
      onComplete();
      setOpen(false);
    },
  });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    const get = (k: string) => String(form.get(k) ?? "").trim();
    const list = (k: string) =>
      get(k)
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    evaluate.mutate({
      stage: get("stage"),
      release_bundle_name: get("bundle"),
      release_bundle_version: get("version"),
      facts: {
        critical_vulns: Number(get("critical")),
        high_vulns: Number(get("high")),
        medium_vulns: Number(get("medium")),
        signed: get("signed") === "yes",
        licenses: list("licenses"),
        evidence_types: list("evidence"),
      },
    });
  };
  const label = nl ? "Handmatig beoordelen" : "Manual evaluation";
  return (
    <>
      <Button
        size="sm"
        onClick={() => {
          evaluate.reset();
          setOpen(true);
        }}
      >
        {label}
      </Button>
      <Dialog
        open={open}
        onOpenChange={(v) => {
          if (!evaluate.isPending) setOpen(v);
        }}
      >
        <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-xl">
          <DialogTitle>
            {label} · {app}
          </DialogTitle>
          <DialogDescription>
            {nl
              ? "Deze beoordeling gebruikt de gegevens die je hier invoert en wordt opgeslagen. Lege lijsten betekenen dat er geen licenties of bewijsstukken zijn."
              : "This records an evaluation using the facts you enter. Empty lists mean no licenses or evidence."}
          </DialogDescription>
          <form className="ar-form" onSubmit={submit}>
            <div className="grid gap-3 sm:grid-cols-3">
              <label>
                Release bundle
                <Input name="bundle" required pattern=".*\S.*" />
              </label>
              <label>
                {nl ? "Versie" : "Version"}
                <Input name="version" required pattern=".*\S.*" />
              </label>
              <label>
                Stage
                <Input name="stage" required pattern=".*\S.*" />
              </label>
              {["critical", "high", "medium"].map((level, i) => (
                <label key={level}>
                  {(nl ? ["Kritiek", "Hoog", "Middel"] : ["Critical", "High", "Medium"])[i]} CVEs
                  <Input name={level} type="number" max={Number.MAX_SAFE_INTEGER} min={0} step={1} required />
                </label>
              ))}
            </div>
            <label>
              {nl ? "Ondertekend" : "Signed"}
              <select name="signed" required defaultValue="">
                <option value="" disabled>
                  {nl ? "Kies een waarde" : "Select a value"}
                </option>
                <option value="yes">{nl ? "Ja" : "Yes"}</option>
                <option value="no">{nl ? "Nee" : "No"}</option>
              </select>
            </label>
            <label>
              {nl ? "Licenties, kommagescheiden" : "Licenses, comma-separated"}
              <Input name="licenses" />
            </label>
            <label>
              {nl ? "Bewijstypen, kommagescheiden" : "Evidence types, comma-separated"}
              <Input name="evidence" />
            </label>
            {evaluate.isError && <ErrorState error={evaluate.error} />}
            <Button type="submit" disabled={evaluate.isPending}>
              {nl ? "Beoordeling opslaan" : "Record evaluation"}
            </Button>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}
