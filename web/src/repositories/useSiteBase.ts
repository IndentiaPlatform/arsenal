/** Base URL of this site: `<urlBase>` of the system configuration, else the page's origin. */
import { useQuery } from "@tanstack/react-query";
import { queries } from "../api";
import { parseBaseUrl } from "../setmeup/model";

export function useSiteBase(): string {
  const conf = useQuery(queries.systemConfiguration());
  return parseBaseUrl(conf.data) ?? window.location.origin;
}
