import { useQuery } from "@tanstack/react-query";
import {
  Combobox,
  ComboboxContent,
  ComboboxEmpty,
  ComboboxInput,
  ComboboxItem,
  ComboboxList,
} from "@indentia/ui/primitives/combobox";
import { Button } from "@indentia/ui/primitives/button";
import { queries } from "../api";
import { useI18n } from "../i18n/i18n";
import { useProjectScope } from "./scope";

const ALL = "";

/** Header project scope: "All projects" or one project key, kept as `?project=`. */
export function ProjectSelector() {
  const { t } = useI18n();
  const projects = useQuery(queries.projects());
  const [project, setProject] = useProjectScope();

  if (projects.isError) {
    return (
      <Button variant="ghost" size="sm" onClick={() => projects.refetch()} title={t("scope.error")}>
        {t("scope.retry")}
      </Button>
    );
  }

  const list = projects.data ?? [];
  const names = new Map(list.map((p) => [p.project_key, p.display_name || p.project_key]));
  // Keep an unknown key from the URL selectable, so the field shows what scopes the page.
  if (project && !names.has(project)) names.set(project, project);
  const items = [ALL, ...names.keys()];
  const label = (v: string) => (v === ALL ? t("scope.all") : (names.get(v) ?? v));

  return (
    <Combobox<string>
      items={items}
      value={project ?? ALL}
      onValueChange={(v: string | null) => setProject(v || undefined)}
      itemToStringLabel={label}
      disabled={projects.isPending}
    >
      <ComboboxInput
        aria-label={t("scope.label")}
        placeholder={projects.isPending ? t("common.loading") : t("scope.all")}
        className="w-48"
      />
      <ComboboxContent>
        <ComboboxEmpty>{t("scope.none")}</ComboboxEmpty>
        <ComboboxList>
          {(item: string) => (
            <ComboboxItem key={item || "__all"} value={item}>
              {label(item)}
            </ComboboxItem>
          )}
        </ComboboxList>
      </ComboboxContent>
    </Combobox>
  );
}
