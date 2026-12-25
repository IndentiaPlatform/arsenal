import { type ComponentProps } from "react";
export type SearchFieldProps = Omit<ComponentProps<"input">, "type" | "className"> & {
    label: string;
    className?: string;
};
export declare function SearchField({ label, className, id, ...props }: SearchFieldProps): import("react").JSX.Element;
//# sourceMappingURL=search-field.d.ts.map