/** Confirmed delete of a permission (task 5.3); stays open to show a refusal. */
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
import { permissions, queries } from "../api";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";

export function DeletePermissionDialog({ name, onClose, onDeleted }: { name: string; onClose: () => void; onDeleted: (message: string) => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () => permissions.remove(name),
    onSuccess: () => {
      client.removeQueries({ queryKey: queries.keys.permission(name) });
      onDeleted(t("perms.deleted", { name }));
    },
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.permissionList }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("perms.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>{t("perms.delete.hint")}</AlertDialogDescription>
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
