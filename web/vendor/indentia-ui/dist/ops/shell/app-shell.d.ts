/** C001 AppShell — branded ops-frame: topbar + rail + secundaire nav + content — ref 004/011/021/030/055 */
import * as React from "react";
import { type StatusBadgeVariant } from "../kpi/status-badge.js";
export type AppShellEnvironment = {
    /** Bv. "LIVE", "BETA", "NOTIONAL". */
    label: string;
    /** Default mapping: LIVE→live, BETA→info, NOTIONAL→notional; anders neutral. */
    variant?: StatusBadgeVariant;
};
export type AppShellProps = {
    /** Merkslot links in de topbar (logo + productnaam). */
    brand?: React.ReactNode;
    /** Actieve module, bv. "Operations Watchtower". */
    module?: string;
    environment?: AppShellEnvironment;
    /** Acties rechts in de topbar (knoppen, toggles). */
    topActions?: React.ReactNode;
    /** Gebruikersslot uiterst rechts (avatar/menu). */
    user?: React.ReactNode;
    /** Optionele smalle icon-rail (C002). */
    rail?: React.ReactNode;
    /** Optioneel uitgeklapt navigatiepaneel naast de rail (C003). */
    secondaryNav?: React.ReactNode;
    /** Tekst van de skip-link naar de content (WCAG 2.4.1). */
    skipLinkLabel?: string;
    children?: React.ReactNode;
    className?: string;
};
export declare function AppShell({ brand, module, environment, topActions, user, rail, secondaryNav, skipLinkLabel, children, className, }: AppShellProps): React.JSX.Element;
//# sourceMappingURL=app-shell.d.ts.map