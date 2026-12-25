import type { FileBrowserController } from "./use-file-browser.js";
import type { FileBrowserLabels, FileNode } from "./types.js";
export type FileListProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
    nodes: FileNode[];
};
export declare function FileList({ controller: c, labels: t, nodes }: FileListProps): import("react").JSX.Element;
//# sourceMappingURL=file-list.d.ts.map