import { type ReactNode } from "react";
import { type Accept } from "react-dropzone";
export type FileUploadStatus = "pending" | "uploading" | "done" | "error";
export type FileUploadItem = {
    id: string;
    file: File;
    status: FileUploadStatus;
    error?: string;
};
export type FileUploadStatusLabels = {
    pending: string;
    uploading: string;
    done: string;
    error: string;
};
export type FileUploadProps = {
    onUpload: (file: File) => Promise<void>;
    /**
     * Called when a file is taken back out of the list (e.g. an accidental
     * upload). Use it to undo the upload server-side. If it rejects, the item is
     * kept in the list and marked as errored so nothing is silently lost.
     */
    onRemove?: (item: FileUploadItem) => void | Promise<void>;
    accept?: Accept;
    multiple?: boolean;
    maxSize?: number;
    disabled?: boolean;
    /** Allow removing files from the list. Defaults to true. */
    removable?: boolean;
    label?: string;
    hint?: string;
    removeLabel?: string;
    /** Status text per upload state. Defaults to Dutch strings. */
    labels?: Partial<FileUploadStatusLabels>;
    renderFileItem?: (item: FileUploadItem) => ReactNode;
    onFilesChange?: (items: FileUploadItem[]) => void;
    className?: string;
};
export declare function FileUpload({ onUpload, onRemove, accept, multiple, maxSize, disabled, removable, label, hint, removeLabel, labels, renderFileItem, onFilesChange, className, }: FileUploadProps): import("react").JSX.Element;
//# sourceMappingURL=file-upload.d.ts.map