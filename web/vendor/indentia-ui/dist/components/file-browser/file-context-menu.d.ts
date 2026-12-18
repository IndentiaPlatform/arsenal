import type { FileBrowserController } from "./use-file-browser.js";
import type { FileBrowserLabels, FileNode } from "./types.js";
type MenuProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
};
/** Menu bij rechtermuisklik op geselecteerde bestanden/mappen. */
export declare function FileItemMenuItems({ controller: c, labels: t, nodes }: MenuProps & {
    nodes: FileNode[];
}): import("react").JSX.Element | null;
/** Menu bij rechtermuisklik op het lege vlak van het bestandsoverzicht. */
export declare function BrowserBackgroundMenuItems({ controller: c, labels: t }: MenuProps): import("react").JSX.Element;
export {};
//# sourceMappingURL=file-context-menu.d.ts.map