export type SwipeCardProps = {
    children: React.ReactNode;
    /** Swipe right past the threshold (e.g. Accept). */
    onSwipeRight?: () => void;
    /** Swipe left past the threshold (e.g. Reject). */
    onSwipeLeft?: () => void;
    /** Stamp shown while dragging right, e.g. "Accept". */
    rightHint?: string;
    /** Stamp shown while dragging left, e.g. "Reject". */
    leftHint?: string;
    /** No dragging (e.g. already-decided card). */
    disabled?: boolean;
    /** Px past which a release triggers the swipe; default 120. */
    threshold?: number;
    className?: string;
};
/**
 * SwipeCard — a Tinder-style swipeable wrapper. Pointer events cover mouse +
 * touch; vertical drags fall through to the page (touch-action: pan-y) so inner
 * content stays scrollable, only horizontal drags decide. Past the threshold the
 * card flies off and fires onSwipeRight/onSwipeLeft. App-agnostic: it owns the
 * gesture, the consumer owns the decision + what comes next.
 */
export declare function SwipeCard({ children, onSwipeRight, onSwipeLeft, rightHint, leftHint, disabled, threshold, className, }: SwipeCardProps): import("react").JSX.Element;
//# sourceMappingURL=swipe-card.d.ts.map