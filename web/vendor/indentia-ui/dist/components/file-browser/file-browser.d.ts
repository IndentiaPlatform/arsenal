import * as React from "react";
import { type UseFileBrowserOptions } from "./use-file-browser.js";
import { type FileBrowserLabels, type FileNode } from "./types.js";
export type FileBrowserProps = UseFileBrowserOptions & {
    /** Labels overschrijven (i18n); Nederlands is de default. */
    labels?: Partial<FileBrowserLabels>;
    className?: string;
    /** Sidebar tonen (default true). */
    showSidebar?: boolean;
    /** Optioneel paneel rechts, bv. een preview van het geselecteerde bestand. */
    detailPanel?: React.ReactNode;
    onSelectionChange?: (nodes: FileNode[]) => void;
};
export declare function FileBrowser({ labels, className, showSidebar, detailPanel, onSelectionChange, ...options }: FileBrowserProps): React.JSX.Element;
//# sourceMappingURL=file-browser.d.ts.map