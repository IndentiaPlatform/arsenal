/**
 * C054 ChartPanel — omkaderd analytics-panel met uppercase titel, subtitel,
 * toolbar-slot (filters/compare) en loading/empty states; children = de
 * chart zelf. Ref: screenshots 009, 028 (Broker OS "CONVERSION FLOW").
 */
import * as React from "react";
export type ChartPanelProps = {
    /** Paneltitel, gerenderd uppercase-xs (bv. "CONVERSION FLOW"). */
    title: string;
    /** Subtitel onder de titel (bv. "Opportunity to Flown with drop-offs"). */
    subtitle?: string;
    /** Toolbar-slot rechtsboven: filters, compare-toggles, periode-selects. */
    toolbar?: React.ReactNode;
    loading?: boolean;
    /** Expliciete empty state (bv. geen data na filteren). */
    empty?: boolean;
    emptyMessage?: string;
    className?: string;
    /** Extra classes op de chart-body (bv. vaste hoogte). */
    contentClassName?: string;
    children?: React.ReactNode;
};
export declare function ChartPanel({ title, subtitle, toolbar, loading, empty, emptyMessage, className, contentClassName, children, }: ChartPanelProps): React.JSX.Element;
//# sourceMappingURL=chart-panel.d.ts.map