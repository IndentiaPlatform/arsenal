import * as React from "react";
export type ProgressBarTone = "default" | "success" | "warning" | "critical" | "info";
export type ProgressBarProps = {
    /** Voortgang 0–100. */
    value: number;
    label?: string;
    /** Toon het percentage rechts van het label. Default true wanneer er een label is. */
    showPercent?: boolean;
    tone?: ProgressBarTone;
    /** Gestreepte, pulserende indicator voor lopende verwerking. */
    animated?: boolean;
    className?: string;
};
export declare function ProgressBar({ value, label, showPercent, tone, animated, className, }: ProgressBarProps): React.JSX.Element;
//# sourceMappingURL=progress-bar.d.ts.map