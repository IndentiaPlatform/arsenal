import * as React from "react";
export type AuditLogTone = "default" | "success" | "warning" | "danger" | "info";
export type AuditLogEntry = {
    id: string;
    /** Reeds geformatteerd tijdstip, bv. "10:42:18" of "6/1/2026 10:42". */
    timestamp: string;
    /** Actor, bv. "Supply Chain Agent" of "j.vermeer". */
    actor: string;
    /** Actietype-chip, bv. "TOOL CALL" of "APPROVED". */
    actionType: string;
    actionTone?: AuditLogTone;
    description: string;
};
export type AuditLogProps = {
    entries: AuditLogEntry[];
    /** Koptekst; default "Audit log". */
    title?: string;
    /** Aantal in de kop tonen (default true). */
    showCount?: boolean;
    className?: string;
};
/**
 * C025 AuditLog — chronologische actie-log met timeline-rail en
 * actietype-chips. Ref screenshot 002 (NSCALE: compacte rijen met
 * tijdstip, actor en actie).
 */
export declare function AuditLog({ entries, title, showCount, className, }: AuditLogProps): React.JSX.Element;
//# sourceMappingURL=audit-log.d.ts.map