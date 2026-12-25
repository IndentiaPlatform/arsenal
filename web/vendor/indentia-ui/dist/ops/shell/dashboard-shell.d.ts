import * as React from "react";
import { Button } from "../../primitives/button.js";
export type DashboardButtonVariant = "primary" | "secondary" | "muted" | "ghost" | "danger";
export type DashboardButtonSize = "sm" | "md" | "icon";
export type DashboardButtonProps = Omit<React.ComponentProps<typeof Button>, "variant" | "size"> & {
    variant?: DashboardButtonVariant;
    size?: DashboardButtonSize;
};
/** A shell-aligned button backed by the library's existing Button primitive. */
export declare function DashboardButton({ variant, size, className, type, ...props }: DashboardButtonProps): React.JSX.Element;
export type DashboardFilterOption = {
    value: string;
    label: string;
};
export type DashboardFilterMenuProps = {
    /** Shown before the current value and used as the radio group's accessible name. */
    label?: string;
    value: string;
    options: DashboardFilterOption[];
    onValueChange: (value: string) => void;
    align?: "start" | "end";
    className?: string;
};
/** A single-choice filter that closes after selection. */
export declare function DashboardFilterMenu({ label, value, options, onValueChange, align, className, }: DashboardFilterMenuProps): React.JSX.Element;
export type DashboardConfirmDialogTone = "default" | "danger";
export type DashboardConfirmDialogProps = {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    title: React.ReactNode;
    description?: React.ReactNode;
    confirmLabel?: React.ReactNode;
    cancelLabel?: React.ReactNode;
    /** Use danger for destructive actions; Cancel still receives initial focus. */
    tone?: DashboardConfirmDialogTone;
    onConfirm: () => void;
    onCancel?: () => void;
    className?: string;
};
/** A controlled confirmation dialog with a safe, Cancel-first focus order. */
export declare function DashboardConfirmDialog({ open, onOpenChange, title, description, confirmLabel, cancelLabel, tone, onConfirm, onCancel, className, }: DashboardConfirmDialogProps): React.JSX.Element;
export type DashboardShellBrand = {
    name: string;
    description?: string;
    logo?: React.ReactNode;
};
export type DashboardShellNavItem = {
    id: string;
    label: string;
    /** A Lucide icon or any component that accepts className and aria-hidden. */
    icon?: React.ElementType;
    /** Renders a colored dot when no icon is supplied. */
    color?: string;
    count?: number;
    /** Renders through linkComponent; items without href render as buttons. */
    href?: string;
};
export type DashboardShellNavSection = {
    id: string;
    title?: string;
    items: DashboardShellNavItem[];
};
export type DashboardShellTab = {
    value: string;
    label: string;
};
export type DashboardShellStatusTone = "success" | "warning" | "neutral";
export type DashboardShellProps = Omit<React.ComponentProps<"div">, "title" | "children" | "ref"> & {
    brand: DashboardShellBrand;
    navigation: DashboardShellNavSection[];
    secondaryNavigation?: DashboardShellNavItem[];
    sidebarFooter?: React.ReactNode;
    title: React.ReactNode;
    headingLevel?: 1 | 2 | 3;
    status?: string;
    statusTone?: DashboardShellStatusTone;
    headerActions?: React.ReactNode;
    tabs?: DashboardShellTab[];
    filters?: React.ReactNode;
    toolbarActions?: React.ReactNode;
    children?: React.ReactNode;
    activeItemId?: string;
    defaultActiveItemId?: string;
    onActiveItemChange?: (id: string) => void;
    tab?: string;
    defaultTab?: string;
    onTabChange?: (value: string) => void;
    sidebarWidth?: number;
    defaultSidebarWidth?: number;
    /** Pointer dragging reports once at drag end; keyboard changes report immediately. */
    onSidebarWidthChange?: (width: number) => void;
    minSidebarWidth?: number;
    maxSidebarWidth?: number;
    navigationLabel?: string;
    /** Application-provided link component; defaults to a plain anchor. */
    linkComponent?: React.ElementType;
};
/**
 * Responsive dashboard frame with grouped navigation, resizable sidebar,
 * persistent tab content, a fixed toolbar region, and a compact drawer.
 */
export declare function DashboardShell({ brand, navigation, secondaryNavigation, sidebarFooter, activeItemId, defaultActiveItemId, onActiveItemChange, title, headingLevel, status, statusTone, headerActions, tabs, tab, defaultTab, onTabChange, filters, toolbarActions, children, sidebarWidth, defaultSidebarWidth, onSidebarWidthChange, minSidebarWidth, maxSidebarWidth, navigationLabel, linkComponent, className, style, ...props }: DashboardShellProps): React.JSX.Element;
//# sourceMappingURL=dashboard-shell.d.ts.map