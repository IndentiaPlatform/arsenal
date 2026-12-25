import * as React from "react";
export type AlertBannerSeverity = "info" | "warning" | "critical" | "success";
export type AlertBannerCta = {
    /** Bv. "REVIEW 6 CHANGES". */
    label: string;
    onClick?: () => void;
};
export type AlertBannerProps = {
    /** Default "warning". */
    severity?: AlertBannerSeverity;
    /** Afzender-tag, bv. "AIP" of "AGENT". */
    source?: string;
    message: React.ReactNode;
    /** Detailregel, bv. "Staged for review · Helios-02 · Cluster A". */
    details?: React.ReactNode;
    cta?: AlertBannerCta;
    onDismiss?: () => void;
    icon?: React.ReactNode;
    className?: string;
};
export declare function AlertBanner({ severity, source, message, details, cta, onDismiss, icon, className, }: AlertBannerProps): React.JSX.Element;
//# sourceMappingURL=alert-banner.d.ts.map