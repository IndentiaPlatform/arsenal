import { type FileBrowserLabels } from "./types.js";
import type { FileBrowserController } from "./use-file-browser.js";
export type StatusBarProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
};
export declare function StatusBar({ controller: c, labels: t }: StatusBarProps): import("react").JSX.Element;
//# sourceMappingURL=status-bar.d.ts.map