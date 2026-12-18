"use client";
import { jsx as _jsx } from "react/jsx-runtime";
import * as React from "react";
/**
 * Scopes every portaled primitive (dialog, sheet, popover, tooltip, menus,
 * select, hover card) to a host element instead of `document.body`.
 *
 * Portals leave the React tree's DOM position, so an overlay opened from inside
 * a themed or scaled subtree would otherwise render outside it and lose the
 * theme tokens and the transform. Wrap such a subtree in this provider and the
 * overlays mount inside `container`.
 *
 * Without a provider nothing changes: primitives portal to `document.body`.
 */
const PortalContainerContext = React.createContext(null);
function PortalContainerProvider({ container, children, }) {
    return (_jsx(PortalContainerContext.Provider, { value: container, children: children }));
}
/** The scoped portal host, or `undefined` so Radix keeps its own default. */
function usePortalContainer() {
    return React.useContext(PortalContainerContext) ?? undefined;
}
export { PortalContainerProvider, usePortalContainer };
//# sourceMappingURL=portal-container.js.map