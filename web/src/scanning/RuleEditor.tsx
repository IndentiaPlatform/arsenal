import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { queries } from "../api";
import { scanning, type Policy, type Watch } from "../api/scanning";
import { useI18n } from "../i18n/i18n";
import { ErrorState } from "../components/State";

// The guided editor creates one security rule or one repository watch.
// Preserve advanced documents as-is when editing (including multi-rule policies).
export function RuleEditor({ policy, doc, project }: { policy: boolean; doc?: Policy | Watch; project?: string }) {
  const nl = useI18n().locale === "nl";
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [severity, setSeverity] = useState("High");
  const [block, setBlock] = useState(false);
  const [fail, setFail] = useState(false);
  const [active, setActive] = useState(false);
  const [repo, setRepo] = useState("");
  const [assignment, setAssignment] = useState("");
  const [advanced, setAdvanced] = useState(doc ? JSON.stringify(doc, null, 2) : undefined);
  const simpleWatch = !policy && advanced === undefined;
  const repos = useQuery({ ...queries.repositories(project ? { project } : {}), enabled: simpleWatch });
  const policies = useQuery({
    queryKey: ["scanning", "assignment", project],
    queryFn: () => scanning.policies(project),
    enabled: simpleWatch,
  });
  const choice = policies.data?.find((p) => p.name === assignment);
  const output = policy
    ? {
        name: name.trim(),
        type: "security",
        description: description.trim(),
        rules: [
          {
            name: "minimum-severity",
            priority: 1,
            criteria: { min_severity: severity },
            actions: { block_download: { active: block }, fail_build: fail },
          },
        ],
      }
    : {
        general_data: { name: name.trim(), description: description.trim(), active },
        project_resources: { resources: [{ type: "repository", bin_mgr_id: "default", name: repo }] },
        assigned_policies: [{ name: assignment, type: choice?.type ?? "security" }],
      };
  const json = JSON.stringify(output, null, 2);
  if (advanced !== undefined)
    return (
      <label>
        JSON
        <textarea
          name="json"
          rows={17}
          spellCheck={false}
          required
          className="font-mono text-xs"
          defaultValue={advanced}
        />
      </label>
    );
  return (
    <>
      <label>
        {nl ? "Naam" : "Name"}
        <Input value={name} onChange={(e) => setName(e.target.value)} required />
      </label>
      <label>
        {nl ? "Beschrijving" : "Description"}
        <Input value={description} onChange={(e) => setDescription(e.target.value)} />
      </label>
      {policy ? (
        <>
          <label>
            {nl ? "Minimale ernst" : "Minimum severity"}
            <select value={severity} onChange={(e) => setSeverity(e.target.value)}>
              {["Critical", "High", "Medium", "Low", "All Severities"].map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
          </label>
          <label>
            <input type="checkbox" checked={block} onChange={(e) => setBlock(e.target.checked)} />
            {nl ? "Downloads blokkeren" : "Block downloads"}
          </label>
          <label>
            <input type="checkbox" checked={fail} onChange={(e) => setFail(e.target.checked)} />
            {nl ? "Build laten mislukken" : "Fail the build"}
          </label>
        </>
      ) : (
        <>
          {repos.isError && <ErrorState error={repos.error} onRetry={() => repos.refetch()} />}
          {policies.isError && <ErrorState error={policies.error} onRetry={() => policies.refetch()} />}
          <label>
            Repository
            <select required value={repo} onChange={(e) => setRepo(e.target.value)}>
              <option value="">{nl ? "Kies een repository" : "Choose a repository"}</option>
              {repos.data?.items.map((r) => (
                <option key={r.key}>{r.key}</option>
              ))}
            </select>
          </label>
          <label>
            {nl ? "Beleid" : "Policy"}
            <select required value={assignment} onChange={(e) => setAssignment(e.target.value)}>
              <option value="">{nl ? "Kies beleid" : "Choose a policy"}</option>
              {policies.data?.map((p) => (
                <option key={p.name} value={p.name}>
                  {p.name} · {p.type}
                </option>
              ))}
            </select>
          </label>
          <label>
            <input type="checkbox" checked={active} onChange={(e) => setActive(e.target.checked)} />
            {nl ? "Bewaking inschakelen" : "Activate watch"}
          </label>
        </>
      )}
      <input type="hidden" name="json" value={json} />
      <Button type="button" className="self-start" variant="outline" onClick={() => setAdvanced(json)}>
        {nl ? "Verder in JSON" : "Continue in JSON"}
      </Button>
    </>
  );
}
