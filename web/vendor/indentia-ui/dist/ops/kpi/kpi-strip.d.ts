import * as React from "react";
import { type MetricCardProps } from "./metric-card.js";
export type KpiStripMetric = Omit<MetricCardProps, "dense" | "onClick" | "className"> & {
    id: string;
};
export type KpiStripProps = {
    metrics: KpiStripMetric[];
    /** Compacte tegels (Hertz-dichtheid). */
    dense?: boolean;
    /** Plakt de strip bovenaan de scroll-container. */
    sticky?: boolean;
    onMetricClick?: (id: string) => void;
    className?: string;
};
export declare function KpiStrip({ metrics, dense, sticky, onMetricClick, className, }: KpiStripProps): React.JSX.Element;
//# sourceMappingURL=kpi-strip.d.ts.map