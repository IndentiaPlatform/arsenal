import * as React from "react";
export type FleetAgentStatus = "active" | "idle" | "working";
/** Kleurtoon van de afkorting-chip (mapt op chart-tokens). */
export type FleetAgentTone = "teal" | "cyan" | "violet" | "amber" | "slate";
export type FleetAgent = {
    id: string;
    /** Initialen/afkorting in de chip, bv. "SC". */
    abbr: string;
    /** Naam, bv. "Supply Chain Agent". */
    name: string;
    taskCount: number;
    status: FleetAgentStatus;
    tone?: FleetAgentTone;
};
export type AgentFleetPanelProps = {
    agents: FleetAgent[];
    /** id van de geselecteerde/actieve agent (uitgelichte kaart). */
    activeAgentId?: string;
    onSelect?: (agent: FleetAgent) => void;
    /** Koptekst; zonder waarde wordt "AI FLEET · n ACTIVE · m TASKS" afgeleid. */
    header?: string;
    /** Verberg de koptekst volledig. */
    hideHeader?: boolean;
    className?: string;
};
/**
 * C016 AgentFleetPanel — compacte lijst van AI-agents met taken/status.
 * Ref screenshots 001/004/005/006 (NSCALE sidebar "AI FLEET · 3 ACTIVE ·
 * 12 TASKS": kaarten met abbr-chip links, naam + "n tasks", statuspunt).
 */
export declare function AgentFleetPanel({ agents, activeAgentId, onSelect, header, hideHeader, className, }: AgentFleetPanelProps): React.JSX.Element;
//# sourceMappingURL=agent-fleet-panel.d.ts.map