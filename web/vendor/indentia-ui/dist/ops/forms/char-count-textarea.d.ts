import * as React from "react";
export type CharCountTextareaProps = {
    value: string;
    onChange?: (value: string) => void;
    /** Hard maximum; invoer wordt afgekapt en de teller toont "(n / max)". */
    maxLength: number;
    label?: string;
    description?: string;
    placeholder?: string;
    disabled?: boolean;
    id?: string;
    className?: string;
};
/**
 * C050-deel CharCountTextarea — textarea met karakterteller rechtsonder,
 * zoals het Apollo-recall "Description"-veld met "(45 / 500)"
 * (ref screenshot 035).
 */
export declare function CharCountTextarea({ value, onChange, maxLength, label, description, placeholder, disabled, id, className, }: CharCountTextareaProps): React.JSX.Element;
//# sourceMappingURL=char-count-textarea.d.ts.map