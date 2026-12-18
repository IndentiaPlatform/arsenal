import * as React from "react";
import type { FileNode } from "./types.js";
/** Bytes → compacte nl-NL-weergave ("1,2 MB"). */
export declare function formatBytes(size: number | undefined): string;
/** ISO-datum → "12-3-2026 14:03"; leeg bij ontbrekende datum. */
export declare function formatModified(iso: string | undefined): string;
/** Bestandstype-icoon op extensie/mimeType; kleuren via semantische tokens. */
export declare function FileTypeIcon({ node, className, }: {
    node: FileNode;
    className?: string;
}): React.JSX.Element;
export type RenameInputProps = {
    defaultValue: string;
    onCommit: (name: string) => void;
    onCancel: () => void;
    className?: string;
};
/**
 * Inline hernoemveld (Verkenner-stijl): Enter/blur = commit, Escape = annuleren.
 * De bestandsextensie wordt niet mee-geselecteerd bij focus.
 */
export declare function RenameInput({ defaultValue, onCommit, onCancel, className, }: RenameInputProps): React.JSX.Element;
//# sourceMappingURL=file-rows.d.ts.map