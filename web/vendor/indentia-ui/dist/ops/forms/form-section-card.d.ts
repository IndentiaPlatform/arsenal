import * as React from "react";
import type { LucideIcon } from "lucide-react";
export type FormSectionCardProps = {
    /** Sectie-icoon links van de titel. */
    icon?: LucideIcon;
    title: string;
    /** Korte helper-tekst onder de titel. */
    description?: string;
    /** Slot rechtsboven, bv. een "Learn more"-link. */
    learnMore?: React.ReactNode;
    children?: React.ReactNode;
    className?: string;
};
/**
 * C050-deel FormSectionCard — sectiekader met icoon + titelkop voor
 * formulierblokken zoals "Select Releases to recall", "Description" en
 * "Roll-off strategy" in de Apollo-recall (ref screenshot 035).
 */
export declare function FormSectionCard({ icon: Icon, title, description, learnMore, children, className, }: FormSectionCardProps): React.JSX.Element;
//# sourceMappingURL=form-section-card.d.ts.map