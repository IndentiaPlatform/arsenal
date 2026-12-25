import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { FileText, RefreshCw, Star } from "lucide-react";
import { cn } from "../../lib/utils.js";
const iconByVariant = {
    star: Star,
    doc: FileText,
    cycle: RefreshCw,
};
const toneClasses = {
    neutral: "border-border bg-muted text-muted-foreground",
    primary: "border-primary/30 bg-primary/10 text-primary",
    destructive: "border-destructive/30 bg-destructive/10 text-destructive",
};
/**
 * C052-deel SourceChip — klein afgerond ontology-source chipje (ster/doc/
 * cyclus-icoon + label) zoals de "★PGT14 / 📄PGT14 / 🔄PGT14"-chips in de
 * PartsIQ-resultatentabel (ref screenshot 039, kolom "Ontology Sources").
 */
export function SourceChip({ icon, label, tone = "neutral", className }) {
    const Icon = iconByVariant[icon];
    return (_jsxs("span", { className: cn("inline-flex items-center gap-1 rounded-full border px-1.5 py-0.5 font-mono text-[10px] font-medium", toneClasses[tone], className), children: [_jsx(Icon, { className: "size-2.5", "aria-hidden": true }), label] }));
}
//# sourceMappingURL=source-chip.js.map