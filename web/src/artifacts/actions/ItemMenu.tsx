/**
 * The item actions wherever an item shows outside the details pane: the
 * browser's toolbar (the open folder or repository root), a row of the
 * folder table, a node of the tree and a search hit. It finds out what the
 * details pane already knows: whether the user is an admin and whether the
 * item is a container tag (a multi-arch tag is deleted through the
 * container API, so Delete waits until that is known). A row's menu mounts
 * on its first click, so a folder of thousands of rows asks nothing until
 * then.
 */
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { MoreHorizontal } from "lucide-react";
import { Button } from "@indentia/ui/primitives/button";
import { queries, type RepositorySummary } from "../../api";
import { useI18n } from "../../i18n/i18n";
import { cacheRepo, repoClass } from "../adapter";
import { useDockerTag } from "../details/DockerTabs";
import { isManifestList, platformLabel, shortDigest } from "../details/packageModel";
import { ItemActions, type ActionsVariant, type ItemChange } from "./ItemActions";

export type ItemMenuProps = {
  repo: RepositorySummary;
  /** Repository-relative path ("" is the repository root). */
  path: string;
  isFile: boolean;
  /** A remote's file the cache does not hold. */
  uncached?: boolean;
  onChanged: (change: ItemChange) => void;
  onNotice?: (message: string) => void;
  onDetails?: () => void;
  onShowFolder?: () => void;
};

export function ConnectedItemActions({
  repo,
  path,
  isFile,
  uncached,
  variant,
  defaultOpen,
  autoFocus,
  ...callbacks
}: ItemMenuProps & { variant: ActionsVariant; defaultOpen?: boolean; autoFocus?: boolean }) {
  const me = useQuery(queries.me());
  const cls = repoClass(repo);
  const storageRepo = cls === "remote" ? cacheRepo(repo.key) : repo.key;
  const stored = !uncached;
  const docker = useDockerTag({
    packageType: repo.packageType,
    repoKey: repo.key,
    storageRepo,
    path,
    isFile,
    fileStored: stored,
  });
  const data = docker.tag ? docker.manifest.data : undefined;
  const list = data && isManifestList(data.manifest) ? data.manifest : undefined;
  const platforms = list?.manifests.map((m) => platformLabel(m.platform) || shortDigest(m.digest));
  return (
    <ItemActions
      key={`${repo.key}/${path}`}
      repo={repo}
      storageRepo={storageRepo}
      path={path}
      isFile={isFile}
      stored={stored}
      isAdmin={me.data?.is_admin === true}
      dockerTag={docker.tag}
      platforms={platforms}
      dockerPending={docker.pending || me.isPending}
      variant={variant}
      defaultOpen={defaultOpen}
      autoFocus={autoFocus}
      {...callbacks}
    />
  );
}

/**
 * The "…" menu of a row, tree node or search hit. It is armed (the real
 * menu mounted) when the pointer reaches the button or it takes focus, so
 * the click lands on the real menu button; a click on the stand-in (a touch
 * without hover) opens the menu once it is mounted.
 */
export function ItemMenu(props: ItemMenuProps) {
  const { t } = useI18n();
  const [armed, setArmed] = useState<{ open: boolean; focus: boolean }>();
  if (armed) return <ConnectedItemActions {...props} variant="menu" defaultOpen={armed.open} autoFocus={armed.focus} />;
  const name = props.path ? (props.path.split("/").pop() ?? props.path) : props.repo.key;
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-xs"
      aria-label={t("artifacts.actions.menuFor", { name })}
      title={t("artifacts.actions.menu")}
      onPointerEnter={() => setArmed({ open: false, focus: false })}
      onFocus={() => setArmed({ open: false, focus: true })}
      onClick={(e) => {
        e.stopPropagation();
        setArmed({ open: true, focus: true });
      }}
    >
      <MoreHorizontal aria-hidden="true" />
    </Button>
  );
}
