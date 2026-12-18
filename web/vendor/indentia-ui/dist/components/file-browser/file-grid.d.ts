import type { FileBrowserController } from "./use-file-browser.js";
import type { FileBrowserLabels, FileNode } from "./types.js";
export type FileGridProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
    nodes: FileNode[];
};
export declare function FileGrid({ controller: c, labels: t, nodes }: FileGridProps): import("react").JSX.Element;
//# sourceMappingURL=file-grid.d.ts.map