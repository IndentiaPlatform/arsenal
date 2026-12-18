import type { ReactNode } from "react";
import { type OpsTone } from "./tones.js";
export type DetailDrawerTab = {
    id: string;
    label: string;
    content: ReactNode;
};
export type DetailDrawerProps = {
    open: boolean;
    onClose?: () => void;
    /** Paneltitel, bv. `"AIRCRAFT DETAILS"`. */
    title: string;
    /** Header-chips naast/onder de titel, bv. type + `AT HOME BASE`. */
    chips?: {
        label: string;
        tone?: OpsTone;
    }[];
    /** Extra header-slot rechts (tijdfilter, toggle — ref 029). */
    headerExtra?: ReactNode;
    tabs?: DetailDrawerTab[];
    defaultTab?: string;
    /** Footer-acties (knoppenrij). */
    footer?: ReactNode;
    /** Breedte van het panel; default 400. */
    width?: number | string;
    /** Inhoud wanneer er geen tabs zijn. */
    children?: ReactNode;
    className?: string;
};
/**
 * C032 DetailDrawer — niet-modale rechter detaildrawer (fixed aside) met
 * CLOSE-knop, titel, chips, tabs en footer-acties. Ref 029 (Aircraft
 * Details OVERVIEW/MAINTENANCE), 032/035.
 */
export declare function DetailDrawer({ open, onClose, title, chips, headerExtra, tabs, defaultTab, footer, width, children, className, }: DetailDrawerProps): import("react").JSX.Element | null;
//# sourceMappingURL=detail-drawer.d.ts.map