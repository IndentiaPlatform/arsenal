"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { ListFilter, X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
import { SearchField } from "../shell/search-field.js";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue, } from "../../primitives/select.js";
/**
 * C023 FilterBar — zoekveld + dropdown-filters + actieve filter-chips +
 * clear-all + view-toggle-slot. Ref 008/039/045/055 (PartsIQ search,
 * Field Navigator county/crop-filters, USDA crop/year).
 */
export function FilterBar({ searchValue, onSearchChange, searchPlaceholder = "Search…", filters = [], onFilterChange, onClearAll, viewToggle, className, }) {
    const active = filters.filter((f) => f.value !== undefined);
    const clearAll = () => {
        if (onClearAll)
            onClearAll();
        else
            active.forEach((f) => onFilterChange?.(f.id, undefined));
    };
    return (_jsxs("div", { className: cn("flex flex-col gap-1.5", className), children: [_jsxs("div", { className: "flex flex-wrap items-center gap-1.5", children: [onSearchChange ? (_jsx(SearchField, { value: searchValue ?? "", onChange: (e) => onSearchChange(e.target.value), placeholder: searchPlaceholder, label: searchPlaceholder, className: "w-52 max-w-full [&_input]:h-7 [&_input]:text-xs [&_svg]:size-3.5" })) : null, filters.map((f) => (_jsxs(Select, { value: f.value ?? "", onValueChange: (v) => onFilterChange?.(f.id, v), children: [_jsxs(SelectTrigger, { "aria-label": f.label, className: "h-7 gap-1 px-2 text-xs [&_svg]:size-3", children: [_jsx(ListFilter, { className: "size-3 text-muted-foreground" }), _jsx(SelectValue, { placeholder: f.label })] }), _jsx(SelectContent, { children: f.options.map((o) => (_jsx(SelectItem, { value: o.value, className: "text-xs", children: o.label }, o.value))) })] }, f.id))), viewToggle ? _jsx("div", { className: "ml-auto flex items-center gap-1", children: viewToggle }) : null] }), active.length > 0 ? (_jsxs("div", { className: "flex flex-wrap items-center gap-1", children: [active.map((f) => {
                        const optionLabel = f.options.find((o) => o.value === f.value)?.label ?? f.value;
                        return (_jsxs("span", { className: "inline-flex items-center gap-1 rounded-full border border-border bg-muted px-2 py-px text-[11px] text-foreground", children: [_jsxs("span", { className: "text-muted-foreground", children: [f.label, ":"] }), optionLabel, _jsx("button", { type: "button", onClick: () => onFilterChange?.(f.id, undefined), "aria-label": `Clear ${f.label} filter`, className: "rounded-full p-px text-muted-foreground hover:text-foreground", children: _jsx(X, { className: "size-3" }) })] }, f.id));
                    }), _jsx(Button, { variant: "ghost", size: "xs", onClick: clearAll, className: "text-muted-foreground", children: "Clear all" })] })) : null] }));
}
//# sourceMappingURL=filter-bar.js.map