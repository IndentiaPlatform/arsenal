/** Confirmed project delete (task 6.1); stays open and shows the refusal when the server says no. */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@indentia/ui/primitives/alert-dialog";
import { projects, queries, type Project } from "../api";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";
import { projectName } from "./model";

export function DeleteProjectDialog({ project, onClose, onDeleted }: { project: Project; onClose: () => void; onDeleted: (message: string) => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const name = projectName(project);
  const remove = useMutation({
    mutationFn: () => projects.remove(project.project_key),
    onSuccess: () => {
      client.removeQueries({ queryKey: queries.keys.project(project.project_key) });
      onDeleted(t("projects.deleted", { name }));
    },
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.projects }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("projects.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>{t("projects.delete.hint", { key: project.project_key })}</AlertDialogDescription>
        </AlertDialogHeader>
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{messageOf(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              // Stay open until the server answered, so a refusal can be shown.
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("users.action.delete")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
