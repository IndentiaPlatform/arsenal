import type { FileNode, ViewQuery, ViewResolver } from "./types.js";
/** Test één node tegen een ViewQuery; alle opgegeven dimensies moeten kloppen (AND). */
export declare function matchesViewQuery(node: FileNode, query: ViewQuery, now?: number): boolean;
/**
 * Bouwt een ViewResolver bovenop een index. De index mag een vaste array zijn
 * of een getter (handig als hij uit een veranderlijke bron wordt afgeleid).
 */
export declare function createVirtualViewResolver(index: FileNode[] | (() => FileNode[])): ViewResolver;
//# sourceMappingURL=virtual-view-adapter.d.ts.map