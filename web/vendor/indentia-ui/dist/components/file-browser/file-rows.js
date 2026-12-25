/**
 * Gedeelde presentatie-helpers voor lijst- en rasterweergave: bestandstype-
 * iconen, byte/datum-formattering (nl-NL) en het inline-hernoemveld.
 */
"use client";
import { jsx as _jsx } from "react/jsx-runtime";
import * as React from "react";
import { File, FileArchive, FileAudio, FileCode, FileImage, FileSpreadsheet, FileText, FileVideo, Folder, } from "lucide-react";
import { cn } from "../../lib/utils.js";
/** Bytes → compacte nl-NL-weergave ("1,2 MB"). */
export function formatBytes(size) {
    if (size === undefined || size === null)
        return "—";
    if (size < 1024)
        return `${size} B`;
    const units = ["KB", "MB", "GB", "TB"];
    let value = size;
    let unit = "B";
    for (const u of units) {
        if (value < 1024)
            break;
        value /= 1024;
        unit = u;
    }
    const formatted = new Intl.NumberFormat("nl-NL", {
        maximumFractionDigits: value >= 100 ? 0 : 1,
    }).format(value);
    return `${formatted} ${unit}`;
}
const DATE_FORMAT = new Intl.DateTimeFormat("nl-NL", {
    dateStyle: "short",
    timeStyle: "short",
});
/** ISO-datum → "12-3-2026 14:03"; leeg bij ontbrekende datum. */
export function formatModified(iso) {
    if (!iso)
        return "—";
    const time = Date.parse(iso);
    if (Number.isNaN(time))
        return "—";
    return DATE_FORMAT.format(time);
}
const CODE_EXTENSIONS = new Set([
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "py", "rs", "go", "java",
    "html", "css", "scss", "yaml", "yml", "toml", "xml", "sql", "sh", "md",
]);
const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "bmp"]);
const AUDIO_EXTENSIONS = new Set(["mp3", "wav", "ogg", "flac", "m4a"]);
const VIDEO_EXTENSIONS = new Set(["mp4", "webm", "mov", "mkv", "avi"]);
const ARCHIVE_EXTENSIONS = new Set(["zip", "tar", "gz", "tgz", "rar", "7z"]);
const SHEET_EXTENSIONS = new Set(["csv", "xlsx", "xls", "ods", "parquet", "tsv"]);
const TEXT_EXTENSIONS = new Set(["txt", "pdf", "doc", "docx", "odt", "rtf"]);
/** Bestandstype-icoon op extensie/mimeType; kleuren via semantische tokens. */
export function FileTypeIcon({ node, className, }) {
    if (node.kind === "folder") {
        return _jsx(Folder, { className: cn("fill-primary/15 text-primary", className), "aria-hidden": true });
    }
    const ext = node.extension?.toLowerCase() ?? "";
    const mime = node.mimeType ?? "";
    const props = { className, "aria-hidden": true };
    if (IMAGE_EXTENSIONS.has(ext) || mime.startsWith("image/")) {
        return _jsx(FileImage, { ...props, className: cn("text-chart-2", className) });
    }
    if (AUDIO_EXTENSIONS.has(ext) || mime.startsWith("audio/")) {
        return _jsx(FileAudio, { ...props, className: cn("text-chart-2", className) });
    }
    if (VIDEO_EXTENSIONS.has(ext) || mime.startsWith("video/")) {
        return _jsx(FileVideo, { ...props, className: cn("text-chart-2", className) });
    }
    if (ARCHIVE_EXTENSIONS.has(ext)) {
        return _jsx(FileArchive, { ...props, className: cn("text-chart-5", className) });
    }
    if (SHEET_EXTENSIONS.has(ext)) {
        return _jsx(FileSpreadsheet, { ...props, className: cn("text-chart-1", className) });
    }
    if (CODE_EXTENSIONS.has(ext)) {
        return _jsx(FileCode, { ...props, className: cn("text-chart-3", className) });
    }
    if (TEXT_EXTENSIONS.has(ext) || mime === "application/pdf") {
        return _jsx(FileText, { ...props, className: cn("text-destructive", className) });
    }
    return _jsx(File, { ...props, className: cn("text-muted-foreground", className) });
}
/**
 * Inline hernoemveld (Verkenner-stijl): Enter/blur = commit, Escape = annuleren.
 * De bestandsextensie wordt niet mee-geselecteerd bij focus.
 */
export function RenameInput({ defaultValue, onCommit, onCancel, className, }) {
    const ref = React.useRef(null);
    const doneRef = React.useRef(false);
    React.useEffect(() => {
        const input = ref.current;
        if (!input)
            return;
        input.focus();
        const dot = defaultValue.lastIndexOf(".");
        input.setSelectionRange(0, dot > 0 ? dot : defaultValue.length);
    }, [defaultValue]);
    const finish = (commit) => {
        if (doneRef.current)
            return;
        doneRef.current = true;
        if (commit)
            onCommit(ref.current?.value ?? defaultValue);
        else
            onCancel();
    };
    return (_jsx("input", { ref: ref, defaultValue: defaultValue, "aria-label": "Naam wijzigen", className: cn("h-5 w-full min-w-0 rounded-sm border border-ring bg-background px-1 text-xs outline-none", className), onClick: (e) => e.stopPropagation(), onDoubleClick: (e) => e.stopPropagation(), onKeyDown: (e) => {
            e.stopPropagation();
            if (e.key === "Enter")
                finish(true);
            else if (e.key === "Escape")
                finish(false);
        }, onBlur: () => finish(true) }));
}
//# sourceMappingURL=file-rows.js.map