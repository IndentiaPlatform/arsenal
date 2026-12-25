"use client";
import { useEffect, useRef, useState } from "react";
export function useCopyFeedback(successDuration) {
    const [feedback, setFeedback] = useState(null);
    const latestRequest = useRef(0);
    const timer = useRef(undefined);
    useEffect(() => () => {
        latestRequest.current++;
        clearTimeout(timer.current);
    }, []);
    async function copy(text, key) {
        const request = ++latestRequest.current;
        clearTimeout(timer.current);
        setFeedback(null);
        let status = "copied";
        try {
            await navigator.clipboard.writeText(text);
        }
        catch {
            status = "failed";
        }
        if (request !== latestRequest.current)
            return;
        setFeedback({ key, text, status });
        if (status === "copied") {
            timer.current = setTimeout(() => setFeedback(null), successDuration);
        }
    }
    return { copy, feedback };
}
//# sourceMappingURL=use-copy-feedback.js.map