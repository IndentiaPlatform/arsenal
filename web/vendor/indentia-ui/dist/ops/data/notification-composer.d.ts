export type NotificationComposerProps = {
    /** Submit the entered text for ingestion. Cleared on submit. */
    onSubmit: (text: string) => void;
    busy?: boolean;
    title?: string;
    hint?: string;
    placeholder?: string;
    submitLabel?: string;
    /** Optional one-line feedback under the box, e.g. "Processing — proposal will appear shortly." */
    resultText?: string;
    className?: string;
};
/**
 * NotificationComposer — a free-text ingest box. The consumer wires `onSubmit`
 * to its observation pipeline (text → observation → extraction → proposal);
 * this component only owns the input. ⌘/Ctrl+Enter submits.
 */
export declare function NotificationComposer({ onSubmit, busy, title, hint, placeholder, submitLabel, resultText, className, }: NotificationComposerProps): import("react").JSX.Element;
//# sourceMappingURL=notification-composer.d.ts.map