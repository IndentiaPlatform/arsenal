/**
 * The documentation section that explains an app screen, for the header's help link.
 * `/docs/<section>` opens the first page of that section. Kept free of the content
 * so the shell can import it without pulling the pages into the main bundle.
 */
const HELP: [RegExp, string][] = [
  [/^\/(containers|organizations|container-builds|usage-logs)(\/|$)/, "containers"],
  [/^\/(admin\/)?models(\/|$)/, "models"],
  [/^\/(admin\/(supply-chain|scanning|security)|governance|runtime|distribution)(\/|$)/, "supply-chain"],
  [/^\/admin\/(monitoring|jobs|maintenance|backups|import-export|cleanup)(\/|$)/, "operations"],
  [/^\/admin(\/|$)/, "administration"],
  [/^\/(artifacts|repositories|packages|search|builds|release-bundles)(\/|$)/, "artifacts"],
  [/^\/(profile|tokens)(\/|$)/, "getting-started"],
];

export function docsPathFor(pathname: string): string {
  const hit = HELP.find(([re]) => re.test(pathname));
  return hit ? `/docs/${hit[1]}` : "/docs";
}
