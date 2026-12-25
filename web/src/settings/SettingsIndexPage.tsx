/**
 * `/admin/settings`: the settings pages built so far, as links.
 */
import { FolderTree, KeyRound, Mail, Network, Package, Server, ShieldCheck, Tags, type LucideIcon } from "lucide-react";
import { RegistryModeCard } from "./RegistryModeCard";
import { Link } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Card, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { servedAll, SYSTEM_CONFIG, type Call } from "../api/served";

type SettingsPage = { to: string; icon: LucideIcon; title: MessageKey; description: MessageKey; requires?: Call[] };

const PAGES: SettingsPage[] = [
  { to: "/admin/settings/general", icon: Server, title: "general.title", description: "general.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/proxies", icon: Network, title: "proxies.title", description: "proxies.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/mail", icon: Mail, title: "mail.title", description: "mail.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/layouts", icon: FolderTree, title: "layouts.title", description: "layouts.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/property-sets", icon: Tags, title: "propsets.title", description: "propsets.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/packages", icon: Package, title: "pkgset.title", description: "pkgset.description", requires: SYSTEM_CONFIG },
  { to: "/admin/settings/security", icon: ShieldCheck, title: "secset.title", description: "secset.description" },
  { to: "/admin/security/keys", icon: KeyRound, title: "keys.title", description: "keys.description" },
];

export function SettingsIndexPage() {
  const { t } = useI18n();
  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("settings.title")} description={t("settings.description")} />
      <RegistryModeCard />
      <ul className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        {PAGES.filter((p) => servedAll(...(p.requires ?? []))).map(({ to, icon: Icon, title, description }) => (
          <li key={to}>
            <Card className="relative h-full gap-2 py-4 transition-colors focus-within:ring-2 focus-within:ring-ring hover:bg-muted/50">
              <CardHeader className="px-4">
                <CardTitle className="flex items-center gap-2">
                  <Icon aria-hidden="true" className="size-4" />
                  {/* The link covers the card, so the whole card is clickable. */}
                  <Link to={to} className="after:absolute after:inset-0 focus-visible:outline-none">
                    {t(title)}
                  </Link>
                </CardTitle>
                <CardDescription>{t(description)}</CardDescription>
              </CardHeader>
            </Card>
          </li>
        ))}
      </ul>
    </section>
  );
}
