import * as React from "react";
import { type RunWaypointsLabels } from "./run-waypoints-labels.js";
/** Status of one waypoint (step) of an agent run. */
export type WaypointStatus = "pending" | "active" | "waiting" | "done" | "stopped" | "failed" | "skipped";
/** Whether the agent may take the step on its own: `asks-first` waits for a person, `never` is human work. */
export type WaypointPolicy = "auto" | "asks-first" | "never";
/** Status of the run as a whole. `waiting` means waiting for a person. */
export type RunWaypointsStatus = "running" | "waiting" | "stopped" | "done" | "failed";
export type WaypointSubItem = {
    id: string;
    label: string;
    /** Mono detail on the right, e.g. a file name or a command. */
    detail?: string;
    /** `attention` colours the detail like a waiting step (e.g. "you"). */
    detailTone?: "default" | "attention";
    /** Diff counts, shown as `+added −removed`. */
    added?: number;
    removed?: number;
    /** The text is still streaming in from the caller: a caret follows it. */
    live?: boolean;
};
export type WaypointOption = {
    id: string;
    label: string;
};
export type WaypointQuestion = {
    prompt: string;
    options: WaypointOption[];
    /** Offer "Other…" with a free-text answer. */
    allowOther?: boolean;
    /** The option chosen so far, if the caller knows it. */
    answer?: string;
    /** Show the question, but do not let this viewer answer it. */
    disabled?: boolean;
    /** Small text under the options, e.g. who may answer. */
    hint?: string;
};
export type Waypoint = {
    id: string;
    label: string;
    status: WaypointStatus;
    policy?: WaypointPolicy;
    /** Already formatted, e.g. "11s" or "4 m". */
    duration?: string;
    /** The verb shown while active, e.g. "Editing"; defaults to the running label. */
    activity?: string;
    /** 0..1, how far the active or waiting step is; fills its progress segment. Leave out when unknown. */
    progress?: number;
    subItems?: WaypointSubItem[];
    question?: WaypointQuestion;
    /** A muted line in the step's body, e.g. an honest "nothing recorded". */
    note?: string;
    /** Why the step failed. */
    error?: string;
};
export type WaypointAnswer = {
    optionId: string;
} | {
    text: string;
};
export type RunWaypointsProps = {
    title: React.ReactNode;
    /** E.g. "Run 2814". */
    runLabel?: React.ReactNode;
    status: RunWaypointsStatus;
    /** Already formatted, e.g. "0:14". The component does not tick. */
    elapsed?: string;
    steps: Waypoint[];
    /** Controlled set of expanded steps; leave out to let the component decide (open while not finished). */
    expandedStepIds?: string[];
    onToggleStep?: (stepId: string, open: boolean) => void;
    onStop?: () => void;
    onResume?: () => void;
    onStartOver?: () => void;
    onAnswer?: (stepId: string, answer: WaypointAnswer) => void;
    /** Colour of "needs a person": amber (default) or violet. */
    attentionTone?: "amber" | "violet";
    labels?: Partial<RunWaypointsLabels> | null;
    titleAs?: "h2" | "h3" | "h4";
    className?: string;
};
/**
 * RunWaypoints — an agent run as waypoints: header with status line, timer and stop; one progress segment per step;
 * a vertical timeline whose connector branches to each step's sub-items; an inline question when the run needs a
 * person; a stopped state with resume and start over. Controlled: everything comes in as props and every change
 * animates from the previous props (no internal progress). Reduced motion turns the animation off.
 */
export declare function RunWaypoints({ title, runLabel, status, elapsed, steps, expandedStepIds, onToggleStep, onStop, onResume, onStartOver, onAnswer, attentionTone, labels: labelsIn, titleAs: Title, className, }: RunWaypointsProps): React.JSX.Element;
//# sourceMappingURL=run-waypoints.d.ts.map