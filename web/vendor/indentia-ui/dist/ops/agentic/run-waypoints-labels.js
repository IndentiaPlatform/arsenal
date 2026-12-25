export const runWaypointsLabelsNl = {
    steps: "Stappen van de run",
    progress: "Voortgang",
    progressText: "{n} van {total} stappen klaar",
    stepOf: "stap {n} van {total}",
    waitingForYou: "wacht op jou",
    stoppedAt: "gestopt bij stap {n} van {total}",
    finished: "klaar",
    failedAt: "mislukt bij stap {n} van {total}",
    stop: "Run stoppen",
    resume: "Hervatten",
    startOver: "Opnieuw beginnen",
    elapsed: "Verstreken tijd",
    needsYou: "Wacht op jou",
    running: "Bezig",
    stopped: "Gestopt",
    failed: "Mislukt",
    skipped: "Overgeslagen",
    asksFirst: "Vraagt eerst",
    humanOnly: "Alleen een mens",
    stoppedNotice: "Je hebt de run gestopt. Na dit punt draait niets meer.",
    other: "Anders…",
    otherPlaceholder: "Typ je antwoord",
    send: "Versturen",
    cancel: "Annuleren",
    answers: "Antwoorden",
    expand: "Details tonen",
    collapse: "Details verbergen",
    added: "regels erbij",
    removed: "regels eraf",
    statusDone: "klaar",
    statusPending: "nog niet gestart",
};
export const runWaypointsLabelsEn = {
    steps: "Run steps",
    progress: "Progress",
    progressText: "{n} of {total} steps done",
    stepOf: "step {n} of {total}",
    waitingForYou: "waiting for you",
    stoppedAt: "stopped at step {n} of {total}",
    finished: "finished",
    failedAt: "failed at step {n} of {total}",
    stop: "Stop the run",
    resume: "Resume",
    startOver: "Start over",
    elapsed: "Elapsed time",
    needsYou: "Needs you",
    running: "Running",
    stopped: "Stopped",
    failed: "Failed",
    skipped: "Skipped",
    asksFirst: "Asks first",
    humanOnly: "Human only",
    stoppedNotice: "You stopped the run. Nothing after this point will run.",
    other: "Other…",
    otherPlaceholder: "Type your answer",
    send: "Send",
    cancel: "Cancel",
    answers: "Answers",
    expand: "Show details",
    collapse: "Hide details",
    added: "lines added",
    removed: "lines removed",
    statusDone: "done",
    statusPending: "not started",
};
/** Defaults overridden by the given labels; an undefined or empty override keeps the default. */
export function resolveRunWaypointsLabels(labels) {
    const out = { ...runWaypointsLabelsNl };
    if (!labels)
        return out;
    for (const key of Object.keys(labels)) {
        const value = labels[key];
        if (key in out && typeof value === "string" && value.trim().length > 0)
            out[key] = value;
    }
    return out;
}
/** Fills `{n}` and `{total}` in a label. */
export function fillStep(label, n, total) {
    return label.replace(/\{n\}/g, String(n)).replace(/\{total\}/g, String(total));
}
//# sourceMappingURL=run-waypoints-labels.js.map