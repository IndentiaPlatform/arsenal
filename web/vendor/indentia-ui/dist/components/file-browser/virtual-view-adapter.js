/**
 * Virtuele views ("zoekmappen") — het Outlook Search Folder-patroon bovenop
 * een platte index van FileNodes met metadata (medaillon-stage, project,
 * tags, entiteiten). Sluit aan op ADR-036: een view is een Collectie+filter,
 * geen kopie van de data — de bron blijft system-of-record.
 */
import { ensureDirPath, isWithin } from "./paths.js";
/** Test één node tegen een ViewQuery; alle opgegeven dimensies moeten kloppen (AND). */
export function matchesViewQuery(node, query, now = Date.now()) {
    if (query.pathPrefix) {
        const prefix = ensureDirPath(query.pathPrefix);
        if (node.path === prefix || !isWithin(node.path, prefix))
            return false;
    }
    if (query.extensions?.length) {
        const ext = node.extension?.toLowerCase();
        if (!ext || !query.extensions.map((e) => e.toLowerCase()).includes(ext)) {
            return false;
        }
    }
    if (query.mimeTypes?.length) {
        if (!node.mimeType || !query.mimeTypes.includes(node.mimeType))
            return false;
    }
    if (query.metadata) {
        for (const [key, value] of Object.entries(query.metadata)) {
            if (node.metadata?.[key] !== value)
                return false;
        }
    }
    if (query.modifiedWithinDays !== undefined) {
        if (!node.modifiedAt)
            return false;
        const ageMs = now - Date.parse(node.modifiedAt);
        if (Number.isNaN(ageMs) || ageMs > query.modifiedWithinDays * 86_400_000) {
            return false;
        }
    }
    if (query.text) {
        if (!node.name.toLowerCase().includes(query.text.toLowerCase()))
            return false;
    }
    return true;
}
/**
 * Bouwt een ViewResolver bovenop een index. De index mag een vaste array zijn
 * of een getter (handig als hij uit een veranderlijke bron wordt afgeleid).
 */
export function createVirtualViewResolver(index) {
    return (view) => {
        const nodes = typeof index === "function" ? index() : index;
        return nodes.filter((node) => matchesViewQuery(node, view.query));
    };
}
//# sourceMappingURL=virtual-view-adapter.js.map