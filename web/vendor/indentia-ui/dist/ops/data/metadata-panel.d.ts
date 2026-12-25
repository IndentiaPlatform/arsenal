import type { ReactNode } from "react";
export type MetadataField = {
    label: string;
    value?: ReactNode;
    /** Toon een copy-knop; kopieert `copyValue` of de string-waarde. */
    copyable?: boolean;
    /** Expliciete klembord-waarde wanneer `value` geen string is. */
    copyValue?: string;
    /** Maakt de waarde een link. */
    href?: string;
};
export type MetadataSection = {
    id?: string;
    title: string;
    icon?: ReactNode;
    fields?: MetadataField[];
    /** Tekst wanneer er geen velden zijn (ref 035 "Recall links"). */
    emptyState?: string;
    /** Edit/actie-slot rechts van de sectietitel. */
    action?: ReactNode;
};
export type MetadataPanelProps = {
    sections: MetadataSection[];
    className?: string;
};
/**
 * C031 MetadataPanel — right-rail met key/value-properties per sectie,
 * copy-knoppen, links, empty states en edit-slots. Ref 035 (Apollo
 * Properties/Details/Recall links), 050/053.
 */
export declare function MetadataPanel({ sections, className }: MetadataPanelProps): import("react").JSX.Element;
//# sourceMappingURL=metadata-panel.d.ts.map