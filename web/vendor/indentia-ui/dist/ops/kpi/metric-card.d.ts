import * as React from "react";
export type MetricTrendDirection = "up" | "down" | "flat";
export type MetricTrendTone = "positive" | "negative" | "neutral";
export type MetricTrend = {
    direction: MetricTrendDirection;
    /** Optionele delta-tekst, bv. "+2.4%". */
    value?: string;
    /** Kleurtoon; default volgt de richting (up=positive, down=negative). */
    tone?: MetricTrendTone;
};
export type MetricCardProps = {
    value: React.ReactNode;
    /** Uppercase KPI-label, bv. "UTILIZATION". */
    label: string;
    /** Kleine sublabel-regel, bv. "On-Rent / Active Fleet". */
    subtitle?: string;
    trend?: MetricTrend;
    icon?: React.ReactNode;
    /** Compacte variant (gebruikt door KpiStrip `dense`). */
    dense?: boolean;
    /** Maakt de tegel klikbaar (rendert een button). */
    onClick?: () => void;
    className?: string;
};
export declare function MetricCard({ value, label, subtitle, trend, icon, dense, onClick, className, }: MetricCardProps): React.JSX.Element;
//# sourceMappingURL=metric-card.d.ts.map