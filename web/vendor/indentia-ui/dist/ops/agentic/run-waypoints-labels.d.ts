/**
 * Visible text of RunWaypoints. The component takes `labels` as a partial override of these Dutch defaults, the way
 * src/ops/effect/effect-labels.ts does it; `runWaypointsLabelsEn` is the English set. `{n}` and `{total}` are
 * replaced with the step number and the number of steps.
 */
export interface RunWaypointsLabels {
    steps: string;
    progress: string;
    progressText: string;
    stepOf: string;
    waitingForYou: string;
    stoppedAt: string;
    finished: string;
    failedAt: string;
    stop: string;
    resume: string;
    startOver: string;
    elapsed: string;
    needsYou: string;
    running: string;
    stopped: string;
    failed: string;
    skipped: string;
    asksFirst: string;
    humanOnly: string;
    stoppedNotice: string;
    other: string;
    otherPlaceholder: string;
    send: string;
    cancel: string;
    answers: string;
    expand: string;
    collapse: string;
    added: string;
    removed: string;
    statusDone: string;
    statusPending: string;
}
export declare const runWaypointsLabelsNl: RunWaypointsLabels;
export declare const runWaypointsLabelsEn: RunWaypointsLabels;
/** Defaults overridden by the given labels; an undefined or empty override keeps the default. */
export declare function resolveRunWaypointsLabels(labels?: Partial<RunWaypointsLabels> | null): RunWaypointsLabels;
/** Fills `{n}` and `{total}` in a label. */
export declare function fillStep(label: string, n: number, total: number): string;
//# sourceMappingURL=run-waypoints-labels.d.ts.map