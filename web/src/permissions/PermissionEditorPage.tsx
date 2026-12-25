/**
 * `/admin/permissions/new` and `/admin/permissions/:name` (task 5.3): a wizard
 * with Resources, Users, Groups and Review. Review shows the effective actions
 * of every principal before anything is saved. A new permission is one
 * `POST /access/api/v2/permissions`; an edit sends per resource type a `PUT`
 * when it changed and a `DELETE` when it was switched off.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, Trash2 } from "lucide-react";
import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { FormWizard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { ApiError, permissions, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { useLabelled } from "../repositories/RepositoryEditorPage";
import { messageOf } from "../users/UserSheet";
import { DeletePermissionDialog } from "./DeletePermissionDialog";
import { TYPE_KEYS } from "./labels";
import {
  emptyPermissionDraft,
  hasProblems,
  permissionChanges,
  permissionCreateBody,
  permissionDraftOf,
  permissionProblems,
  type PermissionDraft,
  type PermissionProblems,
  type ResourceChange,
} from "./model";
import { PrincipalsStep } from "./PrincipalsStep";
import { ResourcesStep } from "./ResourcesStep";
import { ReviewStep } from "./ReviewStep";

export const PERMISSIONS_LIST = "/admin/permissions";

function BackToList() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  return (
    <div>
      <Button asChild variant="ghost" size="sm">
        <Link to={withScope(PERMISSIONS_LIST, project)}>
          <ArrowLeft aria-hidden="true" />
          {t("perms.back")}
        </Link>
      </Button>
    </div>
  );
}

/** Back to the list with a message for its status line. */
function useDone() {
  const navigate = useNavigate();
  const [project] = useProjectScope();
  return (done: string) => navigate(withScope(PERMISSIONS_LIST, project), { state: { done } });
}

export function PermissionCreatePage() {
  const { t } = useI18n();
  return (
    <section className="flex flex-col gap-4">
      <BackToList />
      <PageHeading title={t("perms.new.title")} description={t("perms.new.hint")} />
      <PermissionWizard initial={emptyPermissionDraft()} creating />
    </section>
  );
}

export function PermissionEditPage() {
  const { t } = useI18n();
  const { name = "" } = useParams();
  const detail = useQuery(queries.permission(name));
  const [deleting, setDeleting] = useState(false);
  const done = useDone();

  let body;
  if (detail.isPending) body = <Loading />;
  else if (detail.isError) {
    body =
      detail.error instanceof ApiError && detail.error.status === 404 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("perms.notFound", { name })}</EmptyTitle>
          </EmptyHeader>
          <EmptyContent>
            <BackToList />
          </EmptyContent>
        </Empty>
      ) : (
        <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
      );
  } else body = <PermissionWizard key={name} initial={permissionDraftOf(detail.data)} creating={false} />;

  return (
    <section className="flex flex-col gap-4">
      <BackToList />
      <PageHeading
        title={t("perms.edit.title", { name })}
        description={t("perms.edit.hint")}
        actions={
          detail.isSuccess ? (
            <Button type="button" variant="outline" onClick={() => setDeleting(true)}>
              <Trash2 aria-hidden="true" />
              {t("users.action.delete")}
            </Button>
          ) : undefined
        }
      />
      {body}
      {deleting ? <DeletePermissionDialog name={name} onClose={() => setDeleting(false)} onDeleted={done} /> : null}
    </section>
  );
}

/** Apply an edit resource type by resource type; the first refusal stops it and names the type. */
async function applyChanges(name: string, changes: ResourceChange[], typeLabel: (c: ResourceChange) => string) {
  for (const c of changes) {
    try {
      if (c.op === "put") await permissions.putResource(name, c.type, c.body);
      else await permissions.removeResource(name, c.type);
    } catch (e) {
      throw new Error(`${typeLabel(c)}: ${messageOf(e)}`, { cause: e });
    }
  }
}

function PermissionWizard({ initial, creating }: { initial: PermissionDraft; creating: boolean }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const done = useDone();
  // The baseline is the copy the wizard opened with: a background refetch must not reset the user's edits.
  const [baseline] = useState(initial);
  const [draft, setDraft] = useState(initial);
  const [step, setStep] = useState(0);
  const [status, setStatus] = useState("");
  const wizard = useLabelled('nav[aria-label="Wizard steps"]', t("perms.steps"));
  const problems = permissionProblems(draft, creating);
  const resourcesOk = !hasProblems(problems);
  // A new permission starts empty: name each problem once the user has edited that part, not on the blank form.
  const [edited, setEdited] = useState({ name: false, resources: false });
  const shown: PermissionProblems = {
    name: edited.name ? problems.name : undefined,
    resources: edited.resources ? problems.resources : undefined,
    targets: edited.resources ? problems.targets : undefined,
  };
  const changes = creating ? [] : permissionChanges(baseline, draft);

  const save = useMutation({
    mutationFn: async () => {
      if (creating) await permissions.create(permissionCreateBody(draft));
      else await applyChanges(draft.name, changes, (c) => t(TYPE_KEYS[c.type]));
    },
    onSuccess: () => done(t(creating ? "perms.created" : "perms.saved", { name: draft.name.trim() })),
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.permissionAdmin }),
  });

  const complete = () => {
    if (!creating && changes.length === 0) {
      setStatus(t("perms.unchanged"));
      return;
    }
    save.mutate();
  };

  const steps = [
    {
      id: "resources",
      title: t("perms.step.resources"),
      description: t("perms.step.resources.hint"),
      valid: resourcesOk,
      content: (
        <ResourcesStep
          draft={draft}
          creating={creating}
          problems={shown}
          onName={(name) => {
            setEdited((e) => ({ ...e, name: true }));
            setDraft((d) => ({ ...d, name }));
          }}
          onResource={(type, patch) => {
            setEdited((e) => ({ ...e, resources: true }));
            setDraft((d) => ({ ...d, resources: { ...d.resources, [type]: { ...d.resources[type], ...patch } } }));
          }}
        />
      ),
    },
    {
      id: "users",
      title: t("perms.step.users"),
      description: t("perms.step.users.hint"),
      content: <PrincipalsStep draft={draft} kind="users" onChange={(users) => setDraft((d) => ({ ...d, users }))} />,
    },
    {
      id: "groups",
      title: t("perms.step.groups"),
      description: t("perms.step.groups.hint"),
      content: <PrincipalsStep draft={draft} kind="groups" onChange={(groups) => setDraft((d) => ({ ...d, groups }))} />,
    },
    {
      id: "review",
      title: t("perms.step.review"),
      description: t("perms.step.review.hint"),
      valid: resourcesOk && !save.isPending,
      content: (
        <div className="flex flex-col gap-4">
          <ReviewStep draft={draft} />
          <p role="status" className="text-sm text-muted-foreground empty:hidden">
            {save.isPending ? t("perms.saving") : status}
          </p>
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(save.error)}</AlertDescription>
            </Alert>
          ) : null}
        </div>
      ),
    },
  ];

  return (
    <div ref={wizard}>
      <FormWizard
        steps={steps}
        currentStep={step}
        // Steps after Resources open only once it is valid (see UI-GAPS 3.2).
        onStepChange={(i) => {
          if (i <= step || i === 0 || resourcesOk) {
            setStatus("");
            setStep(i);
          }
        }}
        onComplete={complete}
        continueLabel={t("repoEdit.continue")}
        backLabel={t("repoEdit.backStep")}
        completeLabel={t(creating ? "perms.create" : "perms.save")}
      />
    </div>
  );
}
