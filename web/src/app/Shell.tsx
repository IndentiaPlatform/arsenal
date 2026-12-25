import { useQuery } from "@tanstack/react-query";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, Outlet, useLocation, useNavigate } from "react-router";
import {
  Activity,
  ArchiveRestore,
  ArrowLeftRight,
  Boxes,
  Box,
  BookOpen,
  CircleHelp,
  Braces,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  CircleUserRound,
  Building2,
  Container,
  Hammer,
  ScrollText,
  CloudCog,
  CloudDownload,
  CodeXml,
  Cpu,
  Database,
  FolderGit2,
  Globe,
  HardDrive,
  KeyRound,
  LayoutDashboard,
  Layers,
  ListTree,
  LockKeyhole,
  LogOut,
  Menu,
  Moon,
  Network,
  Package,
  PanelLeft,
  RadioTower,
  RefreshCcw,
  Rocket,
  Search,
  Server,
  Settings,
  ShieldCheck,
  ShieldUser,
  SlidersHorizontal,
  Sun,
  Terminal,
  Trash2,
  Users,
  UsersRound,
  Webhook,
  Workflow,
  Wrench,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@indentia/ui/primitives/dropdown-menu";
import { Input } from "@indentia/ui/primitives/input";
import { queries } from "../api";
import { useI18n } from "../i18n/i18n";
import { activeItem, NAV_SECTIONS, sectionForPath, visibleSections } from "./nav";
import { setNativeRuntime } from "../api/served";
import { ProjectSelector } from "./ProjectSelector";
import { GlobalSearch } from "../search/GlobalSearch";
import { useProjectScope, withScope } from "./scope";
import { SetMeUpDialog } from "../setmeup/SetMeUpDialog";
import { Loading } from "../components/State";
import { Attribution, Brand } from "./Brand";
import { docsPathFor } from "../docs/help";

const NativeWorkspace = lazy(() => import("../pages/NativeWorkspace").then((m) => ({ default: m.NativeWorkspace })));
const icons: Record<string, LucideIcon> = {
  overview: LayoutDashboard,
  artifacts: Boxes,
  packages: Package,
  builds: Workflow,
  "release-lifecycle": Rocket,
  search: Search,
  governance: ShieldCheck,
  distribution: RadioTower,
  models: Cpu,
  runtime: Activity,
  assurance: ShieldUser,
  providers: LockKeyhole,
  "admin-repositories": Database,
  "admin-replications": RefreshCcw,
  "admin-users": CircleUserRound,
  "admin-groups": Users,
  "admin-roles": UsersRound,
  "admin-tokens": KeyRound,
  "admin-permissions": ShieldCheck,
  "admin-projects": FolderGit2,
  "admin-environments": Layers,
  "admin-lifecycle": ListTree,
  "admin-import-export": ArrowLeftRight,
  "admin-system-transfer": ArchiveRestore,
  "admin-webhooks": Webhook,
  "admin-settings": SlidersHorizontal,
  "admin-maintenance": Wrench,
  "admin-backups": HardDrive,
  "admin-cleanup": Trash2,
  "admin-monitoring": Network,
  "admin-services": Server,
  "admin-storage": Database,
  "admin-logs": Terminal,
  "admin-support": BookOpen,
  "hub-models": Cpu,
  datasets: Database,
  discover: Globe,
  collections: BookOpen,
  ollama: Terminal,
  import: CloudDownload,
  "admin-access-requests": ShieldCheck,
};
const groups = [
  ["Registry", "Register", "admin-repositories", "admin-replications", "models", "distribution"],
  ["Supply chain", "Toeleveringsketen", "assurance", "governance", "runtime"],
  [
    "Identity & access",
    "Identiteit en toegang",
    "providers",
    "admin-users",
    "admin-groups",
    "admin-permissions",
    "admin-roles",
    "admin-tokens",
  ],
  ["Projects", "Projecten", "admin-projects", "admin-environments", "admin-lifecycle", "admin-webhooks"],
  ["Operations", "Beheer", "admin-monitoring", "admin-services", "admin-storage", "admin-logs", "admin-support"],
  [
    "System",
    "Systeem",
    "admin-settings",
    "admin-maintenance",
    "admin-cleanup",
    "admin-backups",
    "admin-import-export",
    "admin-system-transfer",
  ],
];
function preference(name: string) {
  try {
    return localStorage.getItem("arsenal." + name);
  } catch {
    return null;
  }
}
function persist(name: string, value: string) {
  try {
    localStorage.setItem("arsenal." + name, value);
  } catch {
    /* Per-session choice */
  }
}

const matchesNative = (url: string, path: string) =>
  url === path || (path !== "/" && url.startsWith(path + "/")) || (["/organizations", "/containers"].includes(path) && url.startsWith(path + "/"));
type NativeDestination = {
  path: string;
  icon: LucideIcon;
  label: string;
  group: "Registry" | "Hub" | "Containers" | "Operations" | "Identity";
};
function registryPages(isAdmin: boolean, { t, locale }: ReturnType<typeof useI18n>): NativeDestination[] {
  const nl = locale === "nl";
  return [
    { path: "/", icon: Boxes, label: t("nav.artifacts"), group: "Registry" },
    { path: "/models", icon: Cpu, label: t("nav.hubModels"), group: "Hub" },
    { path: "/datasets", icon: Database, label: t("nav.datasets"), group: "Hub" },
    { path: "/discover", icon: Globe, label: t("nav.discover"), group: "Hub" },
    { path: "/collections", icon: BookOpen, label: t("nav.collections"), group: "Hub" },
    { path: "/ollama", icon: Terminal, label: t("nav.ollama"), group: "Hub" },
    { path: "/import", icon: CloudDownload, label: t("nav.import"), group: "Hub" },
    { path: "/organizations", icon: Building2, label: nl ? "Organisaties" : "Organizations", group: "Containers" },
    { path: "/containers", icon: Container, label: nl ? "Containerrepositories" : "Container repositories", group: "Containers" },
    { path: "/container-builds", icon: Hammer, label: "Builds", group: "Containers" },
    { path: "/usage-logs", icon: ScrollText, label: nl ? "Gebruikslog" : "Usage logs", group: "Containers" },
    ...(isAdmin
      ? [
          { path: "/admin/settings", icon: LockKeyhole, label: nl ? "Schrijftoegang registry" : "Registry write access", group: "Operations" as const },
          { path: "/admin/models", icon: Cpu, label: t("nav.models"), group: "Operations" as const },
          { path: "/admin/supply-chain", icon: ShieldCheck, label: nl ? "Toeleveringsketen" : "Supply chain", group: "Operations" as const },
          { path: "/admin/jobs", icon: Workflow, label: nl ? "Taken" : "Jobs", group: "Operations" as const },
          { path: "/admin/access-requests", icon: ShieldCheck, label: t("nav.admin.accessRequests"), group: "Operations" as const },
        ]
      : []),
    { path: "/profile", icon: CircleUserRound, label: nl ? "Mijn toegang" : "My access", group: "Identity" },
    ...(isAdmin ? [{ path: "/admin/oidc", icon: LockKeyhole, label: t("nav.oidc"), group: "Identity" as const }] : []),
  ];
}

function Navigation({
  isAdmin,
  onSetup,
  close,
  native,
}: {
  native: boolean;
  isAdmin: boolean;
  onSetup: () => void;
  close: () => void;
}) {
  const i18n = useI18n();
  const { t, locale } = i18n;
  const nl = locale === "nl";
  const { pathname } = useLocation();
  const [project] = useProjectScope();
  const navigate = useNavigate();
  const [expanded, setExpanded] = useState(() => preference("rail") === "expanded");
  const caption = expanded
    ? nl
      ? "Werkruimtes inklappen"
      : "Collapse workspaces"
    : nl
      ? "Werkruimtes uitklappen"
      : "Expand workspaces";
  const toggleRail = (
    <button
      className="ar-rail-fold"
      aria-expanded={expanded}
      title={caption}
      aria-label={caption}
      onClick={() => {
        setExpanded(!expanded);
        persist("rail", expanded ? "compact" : "expanded");
      }}
    >
      {expanded ? <ChevronsLeft /> : <ChevronsRight />}
      <span>{nl ? "Inklappen" : "Collapse"}</span>
    </button>
  );
  const docsLink = (
    <Link to="/docs" title={t("nav.docs")} aria-label={t("nav.docs")} onClick={close}>
      <BookOpen />
      <span>{t("nav.docs")}</span>
    </Link>
  );
  if (native) {
    const destinations = registryPages(isAdmin, i18n);
    return (
      <>
        <nav className="ar-rail" data-expanded={expanded} aria-label="Registry">
          {destinations.map(({ path, icon: Icon, label }) => (
            <Link
              key={path}
              to={path}
              aria-label={label}
              title={label}
              aria-current={matchesNative(pathname, path) ? "page" : undefined}
              onClick={close}
            >
              <Icon />
              <span>{label}</span>
            </Link>
          ))}
          {docsLink}
          {toggleRail}
        </nav>
        <nav className="ar-nav" aria-label={t("nav.sidebar")}>
          {(
            [
              ["Registry", "Registry"],
              ["Hub", nl ? "Modellen & datasets" : "Models & datasets"],
              ["Containers", "Containers"],
              ["Operations", nl ? "Operaties" : "Operations"],
              ["Identity", nl ? "Identiteit" : "Identity"],
            ] as const
          ).map(([group, label]) => {
            const items = destinations.filter((d) => d.group === group);
            return items.length > 0 ? (
              <div key={group}>
                <strong>{label}</strong>
                {items.map(({ path, icon: Icon, label: itemLabel }) => (
                  <button
                    key={path}
                    aria-current={matchesNative(pathname, path) ? "page" : undefined}
                    onClick={() => {
                      navigate(path);
                      close();
                    }}
                  >
                    <Icon />
                    {itemLabel}
                  </button>
                ))}
              </div>
            ) : null;
          })}
        </nav>
      </>
    );
  }
  const sections = visibleSections(isAdmin);
  const section = sections.find((s) => s.id === sectionForPath(pathname)) ?? sections[0];
  const current = activeItem(pathname);
  const entries =
    section.id === "platform"
      ? [
          ["Platform", "Platform", "overview", "artifacts", "packages", "builds", "release-lifecycle", "search"],
          ["Hub", "Hub", "hub-models", "datasets", "discover", "collections", "ollama", "import"],
        ]
      : groups;
  const destinations = sections.flatMap((s) => s.items);
  return (
    <>
      <nav className="ar-rail" data-expanded={expanded} aria-label={nl ? "Werkruimtes" : "Workspaces"}>
        {sections.map((s) => {
          const Icon = s.id === "platform" ? Boxes : Settings;
          return (
            <Link
              key={s.id}
              aria-label={t(s.key)}
              title={t(s.key)}
              to={withScope(s.items[0].to, project)}
              onClick={close}
              aria-current={section.id === s.id ? "true" : undefined}
            >
              <Icon />
              <span>{t(s.key)}</span>
            </Link>
          );
        })}
        <hr />
        <Link to={withScope("/search/aql", project)} title="AQL" aria-label="AQL" onClick={close}>
          <Braces />
          <span>AQL</span>
        </Link>
        <button
          onClick={onSetup}
          title={t("setmeup.open")}
          aria-label={nl ? "Client configureren" : "Client configuration"}
        >
          <CodeXml />
          <span>{t("setmeup.open")}</span>
        </button>
        {isAdmin && (
          <Link
            to={withScope("/admin/monitoring/services", project)}
            onClick={close}
            title={t("nav.admin.services")}
            aria-label={t("nav.admin.services")}
          >
            <CloudCog />
            <span>{t("nav.admin.services")}</span>
          </Link>
        )}
        {docsLink}
        {toggleRail}
      </nav>
      <nav className="ar-nav" aria-label={t("nav.sidebar")}>
        {entries.map(([en, dutch, ...ids]) => (
          <div key={en}>
            <strong>{nl ? dutch : en}</strong>
            {ids.map((id) => {
              const item = destinations.find((d) => d.id === id);
              if (!item) return null;
              const Icon = icons[id] ?? Box;
              return (
                <button
                  key={id}
                  aria-current={current?.id === id ? "page" : undefined}
                  onClick={() => {
                    navigate(withScope(item.to, project));
                    close();
                  }}
                >
                  <Icon />
                  {t(item.key)}
                </button>
              );
            })}
          </div>
        ))}
        <div className="ar-bottom">
          {isAdmin && section.id === "platform" && (
            <Link to={withScope("/admin/repositories", project)} onClick={close}>
              <Settings />
              {t("nav.admin")}
            </Link>
          )}
          {section.id === "admin" && (
            <Link to={withScope("/", project)} onClick={close}>
              <Boxes />
              {t("nav.platform")}
            </Link>
          )}
          <button onClick={onSetup}>
            <Terminal />
            {t("setmeup.open")}
          </button>
        </div>
      </nav>
    </>
  );
}

export function Shell() {
  const i18n = useI18n();
  const { t, locale, setLocale } = i18n;
  const nl = locale === "nl";
  const me = useQuery(queries.me()).data;
  const native = me?.runtime === "indentiadb";
  setNativeRuntime(native);
  const isAdmin = me?.is_admin === true;
  const name = me?.display_name || me?.username || "—";
  // Several instances can sit behind one proxy host name: show which one answered.
  const instance = useQuery({ ...queries.version(), staleTime: Infinity, retry: false }).data?.instanceName;
  const { pathname } = useLocation();
  const [project] = useProjectScope();
  const navigate = useNavigate();
  const [setup, setSetup] = useState(false);
  const [compact, setCompact] = useState(() => preference("sidebar") === "compact");
  const [dark, setDark] = useState(() => preference("theme") !== "light");
  const mobile = useRef<HTMLDialogElement>(null);
  const content = useRef<HTMLElement>(null);
  const section =
    NAV_SECTIONS.find((s) => s.id === sectionForPath(pathname) && (!s.adminOnly || isAdmin)) ?? NAV_SECTIONS[0];
  const current = activeItem(pathname);
  const item = visibleSections(isAdmin)
    .flatMap((s) => s.items)
    .find((i) => i.id === current?.id);
  const nativeHubRoute =
    /^\/(models|datasets|discover|collections|ollama|import)(\/|$)/.test(pathname) ||
    pathname === "/admin/access-requests";
  const title = native
    ? (registryPages(isAdmin, i18n).find((d) => matchesNative(pathname, d.path))?.label ??
      (pathname === "/models"
        ? t("nav.models")
        : /^(\/artifacts|\/repositories|\/search)(\/|$)/.test(pathname)
          ? t("nav.artifacts")
          : nl
            ? "Niet beschikbaar"
            : "Unavailable"))
    : pathname === "/admin/security/keys" && isAdmin
      ? t("keys.title")
      : item
        ? t(item.key)
        : current && !isAdmin
          ? nl
            ? "Geen toegang"
            : "Access denied"
          : current
            ? nl
              ? "Niet beschikbaar"
              : "Unavailable"
            : pathname === "/profile"
              ? t("nav.profile")
              : pathname === "/tokens"
                ? t("nav.tokens")
                : t("notFound.title");
  const setupClient = () => {
    mobile.current?.close?.();
    setSetup(true);
  };
  useEffect(() => {
    document.title = title + " · Arsenal" + (instance ? ` (${instance})` : "");
    content.current?.scrollTo?.(0, 0);
  }, [title, pathname, instance]);
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("dark", dark);
    root.dataset.theme = root.dataset.iuTheme = dark ? "dark" : "light";
    root.lang = locale;
  }, [dark, locale]);
  const [drawer, setDrawer] = useState(false);
  return (
    <div className="ar-shell" data-compact={compact}>
      <header className="ar-head">
        <button
          className="ar-icon ar-mobile"
          aria-label={t("nav.sidebar")}
          onClick={() => {
            setDrawer(true);
            mobile.current?.showModal();
          }}
        >
          <Menu />
        </button>
        <Link to={withScope("/", project)}>
          <Brand />
        </Link>
        {instance && (
          <span className="ar-instance" title={"Server: " + instance}>
            {instance}
          </span>
        )}
        <button
          className="ar-icon ar-fold"
          title={t("nav.sidebar")}
          aria-label={nl ? "Zijbalk wisselen" : "Toggle sidebar"}
          aria-expanded={!compact}
          onClick={() => {
            setCompact(!compact);
            persist("sidebar", compact ? "full" : "compact");
          }}
        >
          <PanelLeft />
        </button>
        <div className="ar-project">{!native && pathname !== "/admin/models" && <ProjectSelector />}</div>
        <div className="ar-search">
          {native ? (
            <form
              className="ar-quick"
              role="search"
              onSubmit={(event) => {
                event.preventDefault();
                const q = String(new FormData(event.currentTarget).get("q")).trim();
                if (q) navigate("/search?" + new URLSearchParams({ q }));
              }}
            >
              <Search size={16} />
              <Input
                name="q"
                maxLength={512}
                required
                aria-label={nl ? "Snel zoeken" : "Quick search"}
                placeholder={nl ? "Zoek een pad of SHA-256…" : "Find a path or SHA-256…"}
              />
              <button
                type="submit"
                className="ar-icon"
                aria-label={nl ? "Zoekopdracht uitvoeren" : "Submit quick search"}
              >
                <Terminal size={15} />
              </button>
            </form>
          ) : (
            <GlobalSearch />
          )}
        </div>
        <div className="ar-tools">
          <Link
            className="ar-icon"
            to={docsPathFor(pathname)}
            title={t("docs.help")}
            aria-label={t("docs.help")}
          >
            <CircleHelp />
          </Link>
          <button
            className="ar-icon"
            aria-label={nl ? "English" : "Nederlands"}
            title={nl ? "English" : "Nederlands"}
            onClick={() => setLocale(nl ? "en" : "nl")}
          >
            <Globe />
            <span>{locale.toUpperCase()}</span>
          </button>
          <button
            className="ar-icon"
            title={nl ? "Thema wisselen" : "Switch theme"}
            aria-label={nl ? "Thema wisselen" : "Switch theme"}
            onClick={() => {
              setDark(!dark);
              persist("theme", dark ? "light" : "dark");
            }}
          >
            {dark ? <Sun /> : <Moon />}
          </button>
          <DropdownMenu>
            <DropdownMenuTrigger className="ar-avatar" aria-label={nl ? "Gebruikersmenu" : "User menu"}>
              {name
                .trim()
                .split(/\s+/)
                .slice(0, 2)
                .map((s) => s.charAt(0).toUpperCase())
                .join("")}
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="min-w-52">
              <DropdownMenuLabel>{name}</DropdownMenuLabel>
              <DropdownMenuSeparator />
              {!native && (
                <>
                  <DropdownMenuItem asChild>
                    <Link to="/profile">{t("nav.profile")}</Link>
                  </DropdownMenuItem>
                  <DropdownMenuItem asChild>
                    <Link to="/profile?generate=1">{t("nav.generateToken")}</Link>
                  </DropdownMenuItem>
                  <DropdownMenuItem asChild>
                    <Link to="/tokens">{t("nav.tokens")}</Link>
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={setupClient}>{t("setmeup.open")}</DropdownMenuItem>
                  <DropdownMenuSeparator />
                </>
              )}
              <DropdownMenuItem asChild>
                <Link to="/logout">
                  <LogOut />
                  {t("logout")}
                </Link>
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </header>
      <div className="ar-body">
        <aside className="ar-side">
          <Navigation native={native} isAdmin={isAdmin} onSetup={setupClient} close={() => {}} />
        </aside>
        <dialog className="ar-drawer" ref={mobile} aria-label={t("nav.sidebar")} onClose={() => setDrawer(false)}>
          {drawer && (
            <>
              <button
                className="ar-icon"
                aria-label={nl ? "Sluiten" : "Close"}
                onClick={() => mobile.current?.close?.()}
              >
                <X />
              </button>
              <Navigation
                native={native}
                isAdmin={isAdmin}
                onSetup={setupClient}
                close={() => mobile.current?.close?.()}
              />
            </>
          )}
        </dialog>
        <main className="ar-canvas" ref={content}>
          <nav className="ar-crumbs" aria-label={t("nav.breadcrumbs")}>
            {native ? (
              <Link to="/">Registry</Link>
            ) : (
              <Link to={withScope(section.items[0].to, project)}>{t(section.key)}</Link>
            )}
            <ChevronRight />
            {item && !native ? (
              <Link aria-current="page" to={withScope(item.to, project)}>
                {title}
              </Link>
            ) : (
              <span>{title}</span>
            )}
            {!native && project && pathname !== "/admin/models" && <code>{project}</code>}
          </nav>
          <div className="ar-page">
            <Suspense fallback={<Loading />}>
              {native && !nativeHubRoute ? <NativeWorkspace admin={isAdmin} /> : <Outlet />}
            </Suspense>
          </div>
        </main>
      </div>
      <footer className="ar-footer">
        <a href="https://github.com/IndentiaPlatform/arsenal">Arsenal v{__ARSENAL_VERSION__}</a>
        {instance && <span>· {instance}</span>}
        <Attribution />
      </footer>
      {setup && <SetMeUpDialog onClose={() => setSetup(false)} />}
    </div>
  );
}
