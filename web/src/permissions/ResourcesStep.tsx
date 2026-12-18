/**
 * Resources step of the permission editor (task 5.3): per resource type a
 * switch, its targets (for repositories the any/any local/any remote
 * pseudo-keys plus picked repository keys) and the include/exclude patterns.
 */
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { NameChipsField } from "../components/NameChipsField";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { TYPE_KEYS } from "./labels";
import { ANY_TARGETS, hasPatterns, RESOURCE_TYPES, type PermissionDraft, type PermissionProblems, type ResourceDraft, type ResourceType } from "./model";

const ANY_KEYS: Record<(typeof ANY_TARGETS)[number], MessageKey> = {
  ANY: "perms.any.all",
  "ANY LOCAL": "perms.any.local",
  "ANY REMOTE": "perms.any.remote",
};
const isAny = (k: string) => (ANY_TARGETS as readonly string[]).includes(k);

export function ResourcesStep({
  draft,
  creating,
  problems,
  onName,
  onResource,
}: {
  draft: PermissionDraft;
  creating: boolean;
  problems: PermissionProblems;
  onName: (name: string) => void;
  onResource: (type: ResourceType, patch: Partial<ResourceDraft>) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-4">
      {creating ? (
        <TextField
          id="perm-name"
          label={t("perms.field.name")}
          value={draft.name}
          onChange={onName}
          error={problems.name === "required" ? t("perms.problem.nameRequired") : problems.name === "invalid" ? t("perms.problem.nameInvalid") : undefined}
        />
      ) : null}
      {problems.resources ? (
        <Alert role="alert" variant="destructive">
          <AlertDescription>{t("perms.problem.noResources")}</AlertDescription>
        </Alert>
      ) : null}
      {RESOURCE_TYPES.map((type) => (
        <ResourceSection key={type} type={type} r={draft.resources[type]} missing={problems.targets?.[type] === "required"} onChange={(p) => onResource(type, p)} />
      ))}
    </div>
  );
}

function ResourceSection({ type, r, missing, onChange }: { type: ResourceType; r: ResourceDraft; missing: boolean; onChange: (p: Partial<ResourceDraft>) => void }) {
  const { t } = useI18n();
  const title = t(TYPE_KEYS[type]);
  const picked = type === "artifact" ? r.targets.filter((k) => !isAny(k)) : r.targets;
  const anys = r.targets.filter(isAny);
  const setPicked = (names: string[]) => onChange({ targets: [...anys, ...names] });
  return (
    <FormSectionCard title={title} description={t(`perms.type.${type}.hint` as MessageKey)}>
      <div className="flex flex-col gap-3">
        <SwitchField id={`perm-${type}-on`} label={t("perms.resource.include", { type: title })} checked={r.enabled} onChange={(enabled) => onChange({ enabled })} />
        {r.enabled ? (
          <>
            {type === "artifact" ? (
              <fieldset className="flex flex-col gap-2">
                <legend className="mb-1 text-sm font-medium">{t("perms.any.legend")}</legend>
                {ANY_TARGETS.map((k) => (
                  <label key={k} className="flex items-center gap-2 text-sm">
                    <Checkbox
                      checked={anys.includes(k)}
                      onCheckedChange={(on) => onChange({ targets: on === true ? [k, ...r.targets.filter((x) => x !== k)] : r.targets.filter((x) => x !== k) })}
                    />
                    {t(ANY_KEYS[k])}
                  </label>
                ))}
              </fieldset>
            ) : null}
            <NameChipsField
              id={`perm-${type}-targets`}
              label={t(`perms.targets.${type}` as MessageKey)}
              names={picked}
              onChange={setPicked}
              noneText={t("perms.targets.none")}
              addLabel={t("perms.targets.add")}
              removeLabel={(name) => t("perms.targets.remove", { name })}
              hint={t(`perms.targets.${type}.hint` as MessageKey)}
              tags
              invalid={missing ? t("perms.problem.targets") : undefined}
            />
            {hasPatterns(type) ? (
              <>
                {r.mixedPatterns ? (
                  <Alert role="note">
                    <AlertDescription>{t("perms.patterns.mixed")}</AlertDescription>
                  </Alert>
                ) : null}
                <NameChipsField
                  id={`perm-${type}-include`}
                  label={t("perms.patterns.include")}
                  names={r.include}
                  onChange={(include) => onChange({ include })}
                  noneText={t("perms.patterns.includeNone")}
                  addLabel={t("perms.patterns.add")}
                  removeLabel={(name) => t("perms.patterns.remove", { name })}
                  hint={t("perms.patterns.hint")}
                  tags
                />
                <NameChipsField
                  id={`perm-${type}-exclude`}
                  label={t("perms.patterns.exclude")}
                  names={r.exclude}
                  onChange={(exclude) => onChange({ exclude })}
                  noneText={t("perms.patterns.excludeNone")}
                  addLabel={t("perms.patterns.add")}
                  removeLabel={(name) => t("perms.patterns.remove", { name })}
                  hint={t("perms.patterns.hint")}
                  tags
                />
              </>
            ) : null}
          </>
        ) : null}
      </div>
    </FormSectionCard>
  );
}
