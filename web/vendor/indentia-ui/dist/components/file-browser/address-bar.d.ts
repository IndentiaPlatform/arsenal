import * as React from "react";
import { type FileBrowserController } from "./use-file-browser.js";
import type { FileBrowserLabels, FileSystemAdapter, VirtualViewDefinition } from "./types.js";
export type AddressBarProps = {
    controller: FileBrowserController;
    labels: FileBrowserLabels;
    adapters: FileSystemAdapter[];
    views?: VirtualViewDefinition[];
};
export declare function AddressBar({ controller: c, labels: t, adapters, views, }: AddressBarProps): React.JSX.Element;
//# sourceMappingURL=address-bar.d.ts.map