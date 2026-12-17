import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import { IndentiaShell } from "@indentia/ui/shell";
import type { ShellLocale } from "@indentia/ui/shell";
import { BreadcrumbBar, SecondaryNavPanel, type BreadcrumbSegment } from "@indentia/ui/ops/shell";
import { Outlet, useLocation, useNavigate } from "react-router";
import { authPaths, buildUrl, queries } from "../api";
import { withBase } from "./base";
import { useI18n } from "../i18n/i18n";
import { LOCALES, type Locale } from "../i18n/messages";
import { activeItem, NAV_SECTIONS, sectionForPath, visibleSections } from "./nav";
import { ProjectSelector } from "./ProjectSelector";
import { GlobalSearch } from "../search/GlobalSearch";
import { useProjectScope, withScope } from "./scope";
import { SetMeUpDialog } from "../setmeup/SetMeUpDialog";

/**
 * SecondaryNavPanel and BreadcrumbBar render their `<nav>` landmark with a
 * fixed, unlocalised aria-label; put ours on it (UI-GAPS.md).
 */
function useNavLabel(label: string) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector("nav")?.setAttribute("aria-label", label);
  });
  return ref;
}

/** Sidebar: the pages of the active section, as router navigation. */
function SideNav({ isAdmin }: { isAdmin: boolean }) {
  const { t } = useI18n();
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const [project] = useProjectScope();
  const wrap = useNavLabel(t("nav.sidebar"));

  const sectionId = sectionForPath(pathname);
  const section = visibleSections(isAdmin).find((s) => s.id === sectionId) ?? NAV_SECTIONS[0];
  const items = section.items;
  return (
    <div ref={wrap} className="h-full">
      <SecondaryNavPanel
        className="h-full w-full border-r-0"
        sections={[{ id: section.id, title: t(section.key), items: items.map((i) => ({ id: i.id, label: t(i.key) })) }]}
        activeId={activeItem(pathname)?.id}
        onSelect={(id) => {
          const item = items.find((i) => i.id === id);
          if (item) navigate(withScope(item.to, project));
        }}
      />
    </div>
  );
}

function Breadcrumbs({ isAdmin }: { isAdmin: boolean }) {
  const { t } = useI18n();
  const { pathname } = useLocation();
  const [project] = useProjectScope();
  const wrap = useNavLabel(t("nav.breadcrumbs"));
  const section = visibleSections(isAdmin).find((s) => s.id === sectionForPath(pathname));
  const item = activeItem(pathname);
  if (!section) return null;
  const segments: BreadcrumbSegment[] = [{ id: section.id, label: t(section.key), href: withBase(withScope(section.items[0].to, project)) }];
  if (item && item.to !== section.items[0].to) segments.push({ id: item.id, label: t(item.key), href: withBase(withScope(item.to, project)) });
  return (
    <div ref={wrap}>
      <BreadcrumbBar segments={segments} className="mb-4 rounded-md border px-3" />
    </div>
  );
}

/** Platform shell (header, launcher, user menu, footer) around the app routes. */
export function Shell() {
  const { t, locale, setLocale } = useI18n();
  const { pathname } = useLocation();
  const me = useQuery(queries.me());
  const isAdmin = me.data?.is_admin === true;
  const [project] = useProjectScope();
  const sections = visibleSections(isAdmin);
  const current = sectionForPath(pathname);
  const [setupOpen, setSetupOpen] = useState(false);
  const userMenu = useMemo(
    () => ({
      items: [
        { label: t("nav.profile"), href: withBase("/profile") },
        { label: t("nav.generateToken"), href: withBase("/profile?generate=1") },
        { label: t("nav.tokens"), href: withBase("/tokens") },
        { label: t("setmeup.open"), onSelect: () => setSetupOpen(true) },
      ],
    }),
    [t, setSetupOpen],
  );
  // Platform/Administration switch; a single section needs no switch.
  const nav =
    sections.length > 1
      ? sections.map((s) => ({ label: t(s.key), href: withBase(withScope(s.items[0].to, project)), active: s.id === current }))
      : [];

  return (
    <IndentiaShell
      appId="arsenal"
      product={{ name: t("app.name"), accent: "teal" }}
      homeHref={withBase(withScope("/", project))}
      nav={nav}
      center={<GlobalSearch />}
      actions={pathname === "/admin/models" ? [] : [<ProjectSelector key="project" />]}
      sidebar={<SideNav isAdmin={isAdmin} />}
      userMenuExtra={userMenu}
      locale={locale}
      locales={LOCALES}
      onLocaleChange={(l: ShellLocale) => setLocale((LOCALES as string[]).includes(l) ? (l as Locale) : "en")}
      sessionOptions={{ fallbackEndpoint: buildUrl(authPaths.me) }}
      logoutHref={withBase("/logout")}
      loginHref={withBase("/login")}
      notificationsEndpoint={false}
      build={{ imageVersion: __BUILD_IMAGE_VERSION__ }}
    >
      <div className="mx-auto w-full max-w-6xl p-6">
        <Breadcrumbs isAdmin={isAdmin} />
        <Outlet />
      </div>
      {setupOpen ? <SetMeUpDialog onClose={() => setSetupOpen(false)} /> : null}
    </IndentiaShell>
  );
}
