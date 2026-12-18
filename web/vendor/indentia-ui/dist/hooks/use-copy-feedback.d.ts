type CopyFeedback = {
    key?: string;
    text: string;
    status: "copied" | "failed";
};
export declare function useCopyFeedback(successDuration: number): {
    copy: (text: string, key?: string) => Promise<void>;
    feedback: CopyFeedback | null;
};
export {};
//# sourceMappingURL=use-copy-feedback.d.ts.map