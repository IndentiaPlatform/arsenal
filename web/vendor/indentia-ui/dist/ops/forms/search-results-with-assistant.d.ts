import * as React from "react";
export type AssistantOption = {
    id: string;
    label: string;
};
export type SearchResultsWithAssistantProps = {
    /** Zoekbalk-slot bovenaan (chips + query + acties). */
    searchHeader?: React.ReactNode;
    /** Resultaten-slot (bv. een DataTable met ontology-source chips). */
    results?: React.ReactNode;
    /** Naam van de assistent, bv. "PARTner". */
    assistantName: string;
    /** Avatar-afbeelding; zonder URL valt de avatar terug op een bot-icoon. */
    assistantAvatarUrl?: string;
    /** Disambiguatie-vraag, bv. "Which type of top plate are you looking for?". */
    question: string;
    options: AssistantOption[];
    /** Antwoord via optieknop (option-id) of vrije tekst (freeText). */
    onAnswer?: (answer: {
        optionId?: string;
        freeText?: string;
    }) => void;
    onSkip?: () => void;
    onSkipAll?: () => void;
    freeTextPlaceholder?: string;
    skipLabel?: string;
    skipAllLabel?: string;
    className?: string;
};
/**
 * C052 SearchResultsWithAssistant — compositie van zoekkop, resultatentabel en
 * assistent-disambiguatieblok (avatar, vraag, antwoordknoppen, vrije invoer,
 * Skip/Skip all) naar PartsIQ/PARTner: "Which type of top plate are you
 * looking for?" onder de "top plate"-resultaten (ref screenshot 039).
 */
export declare function SearchResultsWithAssistant({ searchHeader, results, assistantName, assistantAvatarUrl, question, options, onAnswer, onSkip, onSkipAll, freeTextPlaceholder, skipLabel, skipAllLabel, className, }: SearchResultsWithAssistantProps): React.JSX.Element;
//# sourceMappingURL=search-results-with-assistant.d.ts.map