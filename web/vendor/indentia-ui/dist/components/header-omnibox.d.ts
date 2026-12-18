import { type ReactNode, type Ref } from "react";
export type HeaderOmniboxProps = {
    /** Huidige zoektekst (controlled). */
    value: string;
    onChange: (value: string) => void;
    /** Enter of de "Zoeken"-knop; knop verborgen indien afwezig. */
    onSearch?: (value: string) => void;
    /** Shift/⌘/Ctrl-Enter of de "Stel een vraag"-knop; knop verborgen indien afwezig. */
    onAsk?: (value: string) => void;
    /**
     * Klik op de dicteer-knop; knop verborgen indien afwezig. Spraak-naar-tekst
     * blijft app-side: de app start/stopt herkenning en voedt het transcript
     * terug via `onChange`.
     */
    onDictate?: () => void;
    /** `aria-pressed` voor de dicteer-knop terwijl de app luistert. */
    dictating?: boolean;
    /**
     * Eigen dicteer-knop-node, gerenderd i.p.v. de ingebouwde mic (voor apps
     * met een bestaand spraakcomponent, bijv. enterprise-search's
     * SpeechInputButton). Wint van `onDictate`.
     */
    micSlot?: ReactNode;
    placeholder?: string;
    searchLabel?: string;
    askLabel?: string;
    clearLabel?: string;
    dictateLabel?: string;
    /** Toetsenbord-hint naast het invoerveld; `null` verbergt hem. */
    kbdHint?: string | null;
    /** Globale ⌘K/Ctrl-K focust het invoerveld. */
    hotkey?: boolean;
    autoFocus?: boolean;
    inputRef?: Ref<HTMLInputElement>;
    className?: string;
};
export declare function HeaderOmnibox({ value, onChange, onSearch, onAsk, onDictate, dictating, micSlot, placeholder, searchLabel, askLabel, clearLabel, dictateLabel, kbdHint, hotkey, autoFocus, inputRef, className, }: HeaderOmniboxProps): import("react").JSX.Element;
//# sourceMappingURL=header-omnibox.d.ts.map