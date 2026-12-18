"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useRef, useState } from "react";
import { cn } from "../../lib/utils.js";
/**
 * SwipeCard — a Tinder-style swipeable wrapper. Pointer events cover mouse +
 * touch; vertical drags fall through to the page (touch-action: pan-y) so inner
 * content stays scrollable, only horizontal drags decide. Past the threshold the
 * card flies off and fires onSwipeRight/onSwipeLeft. App-agnostic: it owns the
 * gesture, the consumer owns the decision + what comes next.
 */
export function SwipeCard({ children, onSwipeRight, onSwipeLeft, rightHint = "", leftHint = "", disabled = false, threshold = 120, className, }) {
    const [dx, setDx] = useState(0);
    const [flying, setFlying] = useState(0);
    const start = useRef(null);
    const horizontal = useRef(false);
    const reset = () => {
        setDx(0);
        start.current = null;
        horizontal.current = false;
    };
    const onPointerDown = (e) => {
        if (disabled || flying)
            return;
        start.current = { x: e.clientX, y: e.clientY };
        horizontal.current = false;
    };
    const onPointerMove = (e) => {
        if (!start.current || disabled || flying)
            return;
        const ddx = e.clientX - start.current.x;
        const ddy = e.clientY - start.current.y;
        if (!horizontal.current) {
            if (Math.abs(ddx) < 8 && Math.abs(ddy) < 8)
                return;
            if (Math.abs(ddx) <= Math.abs(ddy)) {
                // vertical intent → let the page scroll, abandon this gesture
                start.current = null;
                return;
            }
            horizontal.current = true;
            e.currentTarget.setPointerCapture?.(e.pointerId);
        }
        setDx(ddx);
    };
    const fly = (dir) => {
        setFlying(dir);
        window.setTimeout(() => (dir === 1 ? onSwipeRight : onSwipeLeft)?.(), 180);
    };
    const onPointerUp = () => {
        if (!start.current && dx === 0)
            return;
        if (dx > threshold && onSwipeRight)
            fly(1);
        else if (dx < -threshold && onSwipeLeft)
            fly(-1);
        else
            reset();
    };
    const x = flying === 1 ? 700 : flying === -1 ? -700 : dx;
    const rot = x / 18;
    const settling = flying !== 0 || dx === 0;
    const rightOpacity = Math.max(0, Math.min(1, dx / threshold));
    const leftOpacity = Math.max(0, Math.min(1, -dx / threshold));
    return (_jsxs("div", { className: cn("relative select-none", className), style: { touchAction: "pan-y" }, onPointerDown: onPointerDown, onPointerMove: onPointerMove, onPointerUp: onPointerUp, onPointerCancel: onPointerUp, children: [rightHint ? (_jsx("div", { className: "pointer-events-none absolute left-6 top-6 z-10 rounded-md border-[3px] border-chart-1 px-3 py-1 text-lg font-extrabold uppercase tracking-wider text-chart-1", style: { opacity: rightOpacity, transform: "rotate(-12deg)" }, children: rightHint })) : null, leftHint ? (_jsx("div", { className: "pointer-events-none absolute right-6 top-6 z-10 rounded-md border-[3px] border-destructive px-3 py-1 text-lg font-extrabold uppercase tracking-wider text-destructive", style: { opacity: leftOpacity, transform: "rotate(12deg)" }, children: leftHint })) : null, _jsx("div", { style: {
                    transform: `translateX(${x}px) rotate(${rot}deg)`,
                    transition: settling ? "transform 0.2s ease-out, opacity 0.2s ease-out" : "none",
                    opacity: flying ? 0 : 1,
                }, children: children })] }));
}
//# sourceMappingURL=swipe-card.js.map