import * as React from "react";
export type ToolCallStatus = "loading" | "success" | "error";
export type ToolCallBlockProps = {
    /** Tool-aanroep, bv. "fetchOne BomVersion" — eerste token wordt als sleutel uitgelicht. */
    toolName: string;
    /** Query/conditie, bv. "where clusterId = 'HELIOS-02-A' ∧ status = 'In Review'". */
    query?: string;
    status: ToolCallStatus;
    /** Optionele duur-indicatie, bv. "1.4s". */
    duration?: string;
    /** Foutmelding bij status "error". */
    errorMessage?: string;
    /** Response-inhoud bij status "success". */
    children?: React.ReactNode;
    className?: string;
};
/**
 * C018 ToolCallBlock — technisch tool-call-paneel met query en
 * response/loading state. Ref screenshot 006 (NSCALE BOM-agent:
 * "TOOL CALL" → `fetchOne BomVersion` / `where clusterId = 'HELIOS-02-A'
 * ∧ status = 'In Review'` → "TOOL RESPONSE" → "Calling tool…").
 */
export declare function ToolCallBlock({ toolName, query, status, duration, errorMessage, children, className, }: ToolCallBlockProps): React.JSX.Element;
//# sourceMappingURL=tool-call-block.d.ts.map