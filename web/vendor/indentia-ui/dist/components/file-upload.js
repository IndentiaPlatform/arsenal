"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useCallback, useEffect, useRef, useState } from "react";
import { useDropzone } from "react-dropzone";
const defaultStatusLabels = {
    pending: "Wachten",
    uploading: "Uploaden…",
    done: "Klaar",
    error: "Fout",
};
function formatBytes(bytes) {
    if (bytes < 1024)
        return `${bytes} B`;
    if (bytes < 1024 * 1024)
        return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
function defaultRenderItem(item, labels) {
    return (_jsxs("div", { className: "iu-file-upload__item-row", children: [_jsx("div", { className: "iu-file-upload__item-name", title: item.file.name, children: item.file.name }), _jsxs("div", { className: "iu-file-upload__item-meta", children: [_jsx("span", { className: "iu-file-upload__item-size", children: formatBytes(item.file.size) }), _jsxs("span", { role: item.status === "error" ? "alert" : undefined, className: `iu-file-upload__status iu-file-upload__status--${item.status}`, children: [_jsxs("span", { className: "iu-sr-only", children: [item.file.name, ": "] }), item.status === "error" ? (item.error ?? labels.error) : labels[item.status]] })] })] }));
}
export function FileUpload({ onUpload, onRemove, accept, multiple = true, maxSize, disabled, removable = true, label = "Sleep bestanden hierheen of klik om te uploaden", hint, removeLabel = "Verwijderen", labels, renderFileItem, onFilesChange, className, }) {
    const statusLabels = { ...defaultStatusLabels, ...labels };
    const [items, setItems] = useState([]);
    const [removing, setRemoving] = useState(new Set());
    const counter = useRef(0);
    const updateItems = useCallback((updater) => {
        setItems(updater);
    }, []);
    useEffect(() => {
        onFilesChange?.(items);
    }, [items, onFilesChange]);
    const handleDrop = useCallback((accepted) => {
        if (accepted.length === 0)
            return;
        const newItems = accepted.map((file) => ({
            id: `${Date.now()}-${counter.current++}`,
            file,
            status: "pending",
        }));
        updateItems((prev) => [...prev, ...newItems]);
        for (const item of newItems) {
            updateItems((prev) => prev.map((p) => (p.id === item.id ? { ...p, status: "uploading" } : p)));
            onUpload(item.file)
                .then(() => {
                updateItems((prev) => prev.map((p) => (p.id === item.id ? { ...p, status: "done" } : p)));
            })
                .catch((err) => {
                const message = err instanceof Error ? err.message : "Upload mislukt";
                updateItems((prev) => prev.map((p) => p.id === item.id ? { ...p, status: "error", error: message } : p));
            });
        }
    }, [onUpload, updateItems]);
    const handleRemove = useCallback((item) => {
        setRemoving((prev) => new Set(prev).add(item.id));
        Promise.resolve()
            .then(() => onRemove?.(item))
            .then(() => {
            updateItems((prev) => prev.filter((p) => p.id !== item.id));
        })
            .catch((err) => {
            const message = err instanceof Error ? err.message : "Verwijderen mislukt";
            updateItems((prev) => prev.map((p) => p.id === item.id ? { ...p, status: "error", error: message } : p));
        })
            .finally(() => {
            setRemoving((prev) => {
                const next = new Set(prev);
                next.delete(item.id);
                return next;
            });
        });
    }, [onRemove, updateItems]);
    const { getRootProps, getInputProps, isDragActive } = useDropzone({
        onDrop: handleDrop,
        accept,
        multiple,
        maxSize,
        disabled,
    });
    const renderer = renderFileItem ?? ((item) => defaultRenderItem(item, statusLabels));
    return (_jsxs("div", { className: ["iu-file-upload", className].filter(Boolean).join(" "), children: [_jsxs("div", { ...getRootProps({
                    className: [
                        "iu-file-upload__dropzone",
                        isDragActive ? "is-drag-active" : "",
                        disabled ? "is-disabled" : "",
                    ]
                        .filter(Boolean)
                        .join(" "),
                }), children: [_jsx("input", { ...getInputProps({ "aria-label": label }) }), _jsx("div", { className: "iu-file-upload__dropzone-label", "aria-hidden": "true", children: label }), hint && _jsx("div", { className: "iu-file-upload__dropzone-hint", children: hint })] }), items.length > 0 && (_jsx("ul", { className: "iu-file-upload__list", "aria-live": "polite", children: items.map((item) => (_jsxs("li", { className: "iu-file-upload__item", children: [_jsx("div", { className: "iu-file-upload__item-content", children: renderer(item) }), removable && (_jsx("button", { type: "button", className: "iu-file-upload__remove", onClick: () => handleRemove(item), disabled: disabled || removing.has(item.id), "aria-label": `${removeLabel}: ${item.file.name}`, title: removeLabel, children: "\u00D7" }))] }, item.id))) }))] }));
}
//# sourceMappingURL=file-upload.js.map