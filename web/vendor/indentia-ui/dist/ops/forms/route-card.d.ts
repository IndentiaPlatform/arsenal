import * as React from "react";
export type RouteEndpoint = {
    /** Endpoint-naam, bv. "FLL Terminal". */
    label: string;
    address?: string;
    /** Tijdsindicatie, bv. "8:30 AM". */
    time?: string;
};
export type RouteCardChipTone = "neutral" | "primary" | "destructive";
export type RouteCardChip = {
    label: string;
    tone?: RouteCardChipTone;
};
export type RouteCardProps = {
    pickup: RouteEndpoint;
    delivery: RouteEndpoint;
    /** Afstand, bv. "1 mile". */
    distance?: string;
    /** Status/prioriteit-chips, bv. "Awaiting Confirmation", "Priority". */
    chips?: RouteCardChip[];
    pickupLabel?: string;
    deliveryLabel?: string;
    className?: string;
};
/**
 * C038 RouteCard (v1-minimaal) — pickup/delivery-kaart met verticale
 * tijdlijnconnector tussen beide endpoints en afstand/status-chips, naar de
 * Hertz transport-request "Route Details": pickup FLL Terminal → 1 miles →
 * delivery FLL Technician Bay, status "Awaiting Confirmation" + PRIORITY
 * (ref screenshot 015).
 */
export declare function RouteCard({ pickup, delivery, distance, chips, pickupLabel, deliveryLabel, className, }: RouteCardProps): React.JSX.Element;
//# sourceMappingURL=route-card.d.ts.map