/**
 * MemoryAdapter — volledig in-memory bestandssysteem achter de
 * `FileSystemAdapter`-interface. Dient drie doelen:
 * 1. realistische, stateful Storybook-stories (kopiëren/plakken werkt echt);
 * 2. tests van de store zonder netwerk;
 * 3. referentie-implementatie voor echte adapters (S3-BFF, medaillon-index).
 *
 * `latencyMs` simuleert een trage bron om de SWR-cache in actie te zien.
 */
import { baseName, ensureDirPath, extensionOf, isWithin, joinPath, parentPath, } from "./paths.js";
import { FULL_CAPABILITIES, } from "./types.js";
export function createMemoryAdapter(opts) {
    const latencyMs = opts.latencyMs ?? 0;
    /** Alle nodes, gekeyed op pad. Mappen eindigen op "/". */
    const store = new Map();
    const flatten = (seed, dir) => {
        const isFolder = seed.kind === "folder";
        const path = isFolder
            ? `${ensureDirPath(dir)}${seed.name}/`
            : joinPath(dir, seed.name);
        const node = {
            ...seed,
            id: seed.id ?? path,
            path,
            extension: seed.extension ?? (isFolder ? undefined : extensionOf(seed.name)),
            children: undefined,
        };
        delete node.children;
        store.set(path, node);
        for (const child of seed.children ?? [])
            flatten(child, path);
    };
    for (const seed of opts.nodes)
        flatten(seed, "/");
    const delay = () => latencyMs > 0
        ? new Promise((resolve) => setTimeout(resolve, latencyMs))
        : Promise.resolve();
    const childrenOf = (dir) => {
        const base = ensureDirPath(dir);
        const out = [];
        for (const node of store.values()) {
            if (!isWithin(node.path, base) || node.path === base)
                continue;
            // Direct kind: na strippen van base blijft exact één segment over.
            const rest = node.path.slice(base.length);
            const segments = rest.split("/").filter(Boolean);
            if (segments.length === 1)
                out.push(node);
        }
        return out.sort((a, b) => a.kind === b.kind
            ? a.name.localeCompare(b.name, "nl")
            : a.kind === "folder"
                ? -1
                : 1);
    };
    const descendantsOf = (node) => {
        const keys = [node.path];
        if (node.kind === "folder") {
            for (const key of store.keys()) {
                if (key !== node.path && isWithin(key, node.path))
                    keys.push(key);
            }
        }
        return keys;
    };
    /** Unieke naam in `dir`: "naam - kopie.ext", "naam - kopie (2).ext", … */
    const uniqueName = (dir, name, isFolder) => {
        const exists = (candidate) => store.has(isFolder ? `${ensureDirPath(dir)}${candidate}/` : joinPath(dir, candidate));
        if (!exists(name))
            return name;
        const dot = !isFolder ? name.lastIndexOf(".") : -1;
        const stem = dot > 0 ? name.slice(0, dot) : name;
        const ext = dot > 0 ? name.slice(dot) : "";
        for (let i = 1; i < 1000; i++) {
            const candidate = i === 1 ? `${stem} - kopie${ext}` : `${stem} - kopie (${i})${ext}`;
            if (!exists(candidate))
                return candidate;
        }
        return `${stem} - kopie ${Date.now()}${ext}`;
    };
    const subtreeCopy = (node, destDir, newName) => {
        const destPath = node.kind === "folder" ? `${ensureDirPath(destDir)}${newName}/` : joinPath(destDir, newName);
        for (const key of descendantsOf(node)) {
            const source = store.get(key);
            if (!source)
                continue;
            const suffix = key.slice(node.path.length);
            const path = `${destPath}${suffix}`;
            store.set(path, {
                ...source,
                id: path,
                path,
                name: key === node.path ? newName : source.name,
            });
        }
    };
    const subtreeMove = (node, destDir, newName) => {
        const destPath = node.kind === "folder"
            ? `${ensureDirPath(destDir)}${newName}/`
            : joinPath(destDir, newName);
        const keys = descendantsOf(node);
        const moved = keys.map((key) => {
            const source = store.get(key);
            if (!source)
                throw new Error(`Node ontbreekt: ${key}`);
            const suffix = key.slice(node.path.length);
            const path = `${destPath}${suffix}`;
            return {
                key,
                node: {
                    ...source,
                    id: path,
                    path,
                    name: key === node.path ? newName : source.name,
                },
            };
        });
        for (const { key } of moved)
            store.delete(key);
        for (const { node: n } of moved)
            store.set(n.path, n);
    };
    const requireNode = (node) => {
        const found = store.get(node.path);
        if (!found)
            throw new Error(`Niet gevonden: ${node.path}`);
        return found;
    };
    return {
        id: opts.id ?? "memory",
        label: opts.label ?? "Lokale schijf",
        icon: opts.icon,
        capabilities: { ...FULL_CAPABILITIES },
        async list(path, listOpts) {
            await delay();
            const all = childrenOf(path);
            const pageSize = listOpts?.pageSize ?? Math.max(all.length, 1);
            const offset = listOpts?.token ? Number.parseInt(listOpts.token, 10) : 0;
            const nodes = all.slice(offset, offset + pageSize);
            const next = offset + pageSize;
            return { nodes, nextToken: next < all.length ? String(next) : undefined };
        },
        async copy(nodes, destDir) {
            await delay();
            for (const node of nodes) {
                const source = requireNode(node);
                subtreeCopy(source, destDir, uniqueName(destDir, source.name, source.kind === "folder"));
            }
        },
        async move(nodes, destDir) {
            await delay();
            const dest = ensureDirPath(destDir);
            for (const node of nodes) {
                const source = requireNode(node);
                if (source.path === dest)
                    continue;
                if (isWithin(dest, source.path)) {
                    throw new Error("Kan een map niet naar zichzelf verplaatsen");
                }
                subtreeMove(source, dest, uniqueName(dest, source.name, source.kind === "folder"));
            }
        },
        async rename(node, newName) {
            await delay();
            const source = requireNode(node);
            const trimmed = newName.trim();
            if (!trimmed || trimmed === source.name)
                return;
            if (trimmed.includes("/"))
                throw new Error("Naam mag geen / bevatten");
            const dir = parentPath(source.path);
            subtreeMove(source, dir, uniqueName(dir, trimmed, source.kind === "folder"));
        },
        async delete(nodes) {
            await delay();
            for (const node of nodes) {
                const source = requireNode(node);
                for (const key of descendantsOf(source))
                    store.delete(key);
            }
        },
        async mkdir(destDir, name) {
            await delay();
            const finalName = uniqueName(destDir, name.trim() || "Nieuwe map", true);
            const path = `${ensureDirPath(destDir)}${finalName}/`;
            store.set(path, {
                id: path,
                name: finalName,
                kind: "folder",
                path,
                modifiedAt: new Date().toISOString(),
            });
        },
        downloadUrl(node) {
            return `#download${node.path}`;
        },
        async search(query, pathPrefix) {
            await delay();
            const q = query.trim().toLowerCase();
            if (!q)
                return [];
            const prefix = pathPrefix ? ensureDirPath(pathPrefix) : "/";
            const out = [];
            for (const node of store.values()) {
                if (node.path === prefix || !isWithin(node.path, prefix))
                    continue;
                if (node.name.toLowerCase().includes(q))
                    out.push(node);
            }
            return out.sort((a, b) => a.kind === b.kind
                ? a.name.localeCompare(b.name, "nl")
                : a.kind === "folder"
                    ? -1
                    : 1);
        },
    };
}
/** Hulpfunctie voor seeds: korte factory voor bestands-nodes. */
export function seedFile(name, extra) {
    return { kind: "file", name, ...extra };
}
/** Hulpfunctie voor seeds: korte factory voor map-nodes. */
export function seedFolder(name, children = [], extra) {
    return { kind: "folder", name, children, ...extra };
}
/** BaseName re-export voor consumers die paden tonen. */
export { baseName };
//# sourceMappingURL=memory-adapter.js.map