import * as React from "react";
export type DocumentPreviewProcessing = {
    /** Overlay-boodschap, bv. "Building side letter…". */
    message: string;
    /** Sub-boodschap, bv. "Composing the formatted document from the approved clauses.". */
    submessage?: string;
    /** 0–100; weglaten voor indeterminate. */
    progress?: number;
};
export type DocumentPreviewProps = {
    /** Documenttitel in de toolbar. */
    title?: string;
    /** Zoom-percentage voor het label, bv. 100. */
    zoom?: number;
    onZoomIn?: () => void;
    onZoomOut?: () => void;
    onFit?: () => void;
    /** Pagina x van y. */
    page?: number;
    pageCount?: number;
    onPrevPage?: () => void;
    onNextPage?: () => void;
    /** Slot rechts in de toolbar, bv. een Download-knop. */
    downloadSlot?: React.ReactNode;
    /** Inhoud: afbeelding, iframe of eigen viewer. */
    children?: React.ReactNode;
    /** Processing-overlay over de inhoud (OCR/compose-state). */
    processing?: DocumentPreviewProcessing;
    /** Metadata-footer slot onder de inhoud. */
    metadataFooter?: React.ReactNode;
    className?: string;
};
/**
 * C043 DocumentPreview — documentviewer-frame met zoom/fit/pagina-toolbar,
 * download-slot, processing-overlay en metadata-footer. Ref screenshot 038
 * (K&E "Side Letter Preview" met "Building side letter…"-state + Download)
 * en 053 (Landmark Vision GEAR MAP-viewer met zoom-knoppen en voortgang).
 */
export declare function DocumentPreview({ title, zoom, onZoomIn, onZoomOut, onFit, page, pageCount, onPrevPage, onNextPage, downloadSlot, children, processing, metadataFooter, className, }: DocumentPreviewProps): React.JSX.Element;
//# sourceMappingURL=document-preview.d.ts.map