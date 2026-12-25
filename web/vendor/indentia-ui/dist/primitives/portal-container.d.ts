import * as React from "react";
declare function PortalContainerProvider({ container, children, }: {
    /** Host element for portaled content; `null` falls back to `document.body`. */
    container: HTMLElement | null;
    children: React.ReactNode;
}): React.JSX.Element;
/** The scoped portal host, or `undefined` so Radix keeps its own default. */
declare function usePortalContainer(): HTMLElement | undefined;
export { PortalContainerProvider, usePortalContainer };
//# sourceMappingURL=portal-container.d.ts.map