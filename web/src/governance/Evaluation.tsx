import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Dialog, DialogContent, DialogTitle, DialogDescription } from "@indentia/ui/primitives/dialog";
import { governance, lifecycle, stages } from "../api";
import { ErrorState } from "../components/State";
import { useI18n } from "../i18n/i18n";

export function Evaluation({ app, project, onComplete }: { app: string; project?: string; onComplete: () => void }) {
  const nl = useI18n().locale === "nl";
  const [open, setOpen] = useState(false);
  const [bundle, setBundle] = useState("");
  const [version, setVersion] = useState("");
  const [stage, setStage] = useState("");
  const client = useQueryClient();
  const bundles = useQuery({
    queryKey: ["governance", "evaluation-bundles", project],
    queryFn: () => lifecycle.releaseBundleNames(project),
    enabled: open,
    retry: false,
  });
  const records = useQuery({
    queryKey: ["governance", "evaluation-versions", bundle, project],
    queryFn: () => lifecycle.bundleRecords(bundle, project),
    enabled: open && !!bundle,
    retry: false,
  });
  const stagesQ = useQuery({
    queryKey: ["governance", "evaluation-stages", project],
    queryFn: () => stages.list(project),
    enabled: open,
    retry: false,
  });
  const bundleList = (bundles.data ?? []).filter((b) => !!b.release_bundle_name);
  const versions = (records.data?.versions ?? []).map((v) => v.release_bundle_version).filter(Boolean);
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
      stage,
      release_bundle_name: bundle,
      release_bundle_version: version,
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
          setBundle("");
          setVersion("");
          setStage("");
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
                <NativeSelect
                  required
                  value={bundle}
                  onChange={(e) => {
                    setBundle(e.target.value);
                    setVersion("");
                  }}
                >
                  <NativeSelectOption value="">
                    {bundles.isPending
                      ? nl
                        ? "Bundels laden…"
                        : "Loading bundles…"
                      : bundleList.length === 0
                        ? nl
                          ? "Geen releasebundels"
                          : "No release bundles"
                        : nl
                          ? "Kies een bundel"
                          : "Choose a bundle"}
                  </NativeSelectOption>
                  {bundleList.map((b) => (
                    <NativeSelectOption key={b.release_bundle_name} value={b.release_bundle_name}>
                      {b.release_bundle_name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </label>
              <label>
                {nl ? "Versie" : "Version"}
                <NativeSelect
                  required
                  value={version}
                  disabled={!bundle || records.isPending}
                  onChange={(e) => setVersion(e.target.value)}
                >
                  <NativeSelectOption value="">
                    {!bundle
                      ? nl
                        ? "Kies eerst een bundel"
                        : "Choose a bundle first"
                      : records.isPending
                        ? nl
                          ? "Versies laden…"
                          : "Loading versions…"
                        : versions.length === 0
                          ? nl
                            ? "Geen versies"
                            : "No versions"
                          : nl
                            ? "Kies een versie"
                            : "Choose a version"}
                  </NativeSelectOption>
                  {versions.map((v) => (
                    <NativeSelectOption key={v} value={v}>
                      {v}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </label>
              <label>
                Stage
                <NativeSelect required value={stage} onChange={(e) => setStage(e.target.value)}>
                  <NativeSelectOption value="">
                    {stagesQ.isPending
                      ? nl
                        ? "Stages laden…"
                        : "Loading stages…"
                      : (stagesQ.data ?? []).length === 0
                        ? nl
                          ? "Geen stages"
                          : "No stages"
                        : nl
                          ? "Kies een stage"
                          : "Choose a stage"}
                  </NativeSelectOption>
                  {(stagesQ.data ?? []).map((s) => (
                    <NativeSelectOption key={s.name} value={s.name}>
                      {s.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </label>
              {["critical", "high", "medium"].map((level, i) => (
                <label key={level}>
                  {(nl ? ["Kritiek", "Hoog", "Middel"] : ["Critical", "High", "Medium"])[i]} CVEs
                  <Input name={level} type="number" max={Number.MAX_SAFE_INTEGER} min={0} step={1} required />
                </label>
              ))}
            </div>
            {bundles.isError ? <ErrorState error={bundles.error} /> : null}
            {records.isError ? <ErrorState error={records.error} /> : null}
            {stagesQ.isError ? <ErrorState error={stagesQ.error} /> : null}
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
