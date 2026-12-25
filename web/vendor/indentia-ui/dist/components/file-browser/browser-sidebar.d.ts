import type { FileBrowserController } from "./use-file-browser.js";
import type { FileBrowserLabels, FileSystemAdapter, VirtualViewDefinition } from "./types.js";
export type BrowserSidebarProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
    adapters: FileSystemAdapter[];
    views?: VirtualViewDefinition[];
};
export declare function BrowserSidebar({ controller: c, labels: t, adapters, views, }: BrowserSidebarProps): import("react").JSX.Element;
//# sourceMappingURL=browser-sidebar.d.ts.map