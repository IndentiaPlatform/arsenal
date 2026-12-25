/** The descriptor sections of task 3.8, read from and written to the system configuration. */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { artifactory, queries } from "../api";
import { useI18n } from "../i18n/i18n";
import { readConfig, type ConfigSections } from "./configModel";

export class UnreadableConfig extends Error {}

/** The parsed sections; an answer that is not a descriptor is an error. */
export function useConfigSections() {
  const { t } = useI18n();
  return useQuery({
    ...queries.systemConfiguration(),
    // The pages edit this text: always read the current one when they open.
    staleTime: 0,
    select: (xml: string): ConfigSections => {
      const sections = readConfig(xml);
      if (!sections) throw new UnreadableConfig(t("settings.unreadable"));
      return sections;
    },
  });
}

/** Send a merge patch, then read the configuration again. */
export function useConfigPatch<V>(build: (vars: V) => Record<string, unknown>, onSaved?: (vars: V) => void | Promise<void>) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (vars: V) => artifactory.patchConfiguration(build(vars)),
    onSuccess: async (_r, vars) => {
      await client.invalidateQueries({ queryKey: queries.keys.systemConfiguration });
      await onSaved?.(vars);
    },
  });
}
