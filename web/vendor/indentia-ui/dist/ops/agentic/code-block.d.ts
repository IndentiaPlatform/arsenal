export type CodeBlockProps = {
    /** Scriptinhoud, inclusief newlines. */
    code: string;
    /** Taal-tag in de header, bv. "shell". */
    language?: string;
    /** Regels laten wrappen i.p.v. horizontaal scrollen. */
    wrap?: boolean;
    /** Copy-knop tonen (default true). */
    copyable?: boolean;
    className?: string;
};
/**
 * C049 CodeBlock — monospace command/script-blok met header-tag en
 * copy-actie; bewust zonder syntax-highlighting-dependency. Ref
 * screenshot 036 (Security Forge remediation: "🖥 SHELL"-header met
 * copy-icoon boven een donker git/claude-mcp-scriptblok).
 */
export declare function CodeBlock({ code, language, wrap, copyable, className, }: CodeBlockProps): import("react").JSX.Element;
//# sourceMappingURL=code-block.d.ts.map