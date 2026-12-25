/**
 * `/admin/settings/general` (task 9.1): server (custom base URL, server name,
 * date format, upload size, offline mode), folder download, trash can, look
 * and feel (logo), custom messages (banner and login page) and the global
 * replication block, saved together from a dirty-state bar.
 *
 * Read from `GET …/system/configuration`; the base URL goes out with
 * `PUT …/system/configuration/baseUrl`, the rest as one merge patch
 * (`PATCH …/system/configuration`) with only the changed values.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarClock, FolderDown, Image as ImageIcon, Megaphone, Repeat, Server, Trash2, X } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { FileUpload } from "@indentia/ui/components/file-upload";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { artifactory, queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { SwitchField, TextField } from "../repositories/fields";
import {
  formatDate,
  generalChanges,
  generalDraft,
  generalProblems,
  generalValues,
  GENERAL_PROBLEM_KEYS,
  MAX_LOGO_BYTES,
  RANGES,
  readGeneral,
  type GeneralDraft,
  type GeneralField,
  type GeneralSettings,
} from "./generalModel";
import { message, SaveBar } from "./shared";
import { UnreadableConfig } from "./useConfig";

export function GeneralSettingsPage() {
  const { t } = useI18n();
  const config = useQuery({
    ...queries.systemConfiguration(),
    // The page edits these values: always read the current ones when it opens.
    staleTime: 0,
    select: (xml: string): GeneralSettings => {
      const g = readGeneral(xml);
      if (!g) throw new UnreadableConfig(t("settings.unreadable"));
      return g;
    },
  });
  // Kept here: the form remounts after a save, and the result line must survive that.
  const [done, setDone] = useState("");

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else body = <GeneralForm key={JSON.stringify(config.data)} stored={config.data} done={done} setDone={setDone} />;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("general.title")} description={t("general.description")} />
      {body}
    </section>
  );
}

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result));
    r.onerror = () => reject(r.error ?? new Error("read"));
    r.readAsDataURL(file);
  });
}

function GeneralForm({ stored, done, setDone }: { stored: GeneralSettings; done: string; setDone: (s: string) => void }) {
  const { t, locale } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<GeneralDraft>(() => generalDraft(stored));
  const problems = generalProblems(draft);
  const invalid = Object.keys(problems).length > 0;
  const changes = invalid ? undefined : generalChanges(stored, generalValues(draft));
  const dirty = JSON.stringify(draft) !== JSON.stringify(generalDraft(stored));
  const [tried, setTried] = useState(false);

  const save = useMutation({
    mutationFn: async (c: { urlBase?: string; patch?: Record<string, unknown> }) => {
      if (c.urlBase !== undefined) await artifactory.setBaseUrl(c.urlBase);
      if (c.patch) await artifactory.patchConfiguration(c.patch);
    },
    onSuccess: async () => {
      setDone(t("general.saved"));
      await client.invalidateQueries({ queryKey: queries.keys.systemConfiguration });
    },
  });

  const edit = (next: (d: GeneralDraft) => GeneralDraft) => {
    setDone("");
    setDraft(next);
  };
  const err = (f: GeneralField) => {
    const p = problems[f];
    if (!p) return undefined;
    const range = (RANGES as Record<string, readonly [number, number]>)[f];
    return t(GENERAL_PROBLEM_KEYS[p], range ? { min: range[0], max: range[1] } : {});
  };
  const fid = (name: string) => `${id}-${name}`;
  const preview = formatDate(draft.dateFormat, new Date(), locale);
  const fd = draft.folderDownload;
  const tc = draft.trashcan;
  const sm = draft.systemMessage;
  const lm = draft.loginMessage;

  const onLogo = async (file: File) => {
    if (!file.type.startsWith("image/")) throw new Error(t("general.logo.notImage"));
    if (file.size > MAX_LOGO_BYTES) throw new Error(t("general.logo.tooLarge", { max: MAX_LOGO_BYTES / 1024 }));
    const url = await readAsDataUrl(file);
    edit((d) => ({ ...d, logo: url }));
  };

  return (
    <form
      noValidate
      aria-label={t("general.title")}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (invalid || !changes || save.isPending) return;
        if (changes.urlBase === undefined && !changes.patch) return;
        save.mutate(changes);
      }}
    >
      <div className="grid gap-4 xl:grid-cols-2">
        <FormSectionCard icon={Server} title={t("general.server")} description={t("general.server.description")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={fid("urlBase")}
              label={t("general.urlBase")}
              hint={t("general.urlBase.hint")}
              value={draft.urlBase}
              inputMode="url"
              autoComplete="url"
              error={err("urlBase")}
              onChange={(v) => edit((d) => ({ ...d, urlBase: v }))}
            />
            <TextField
              id={fid("serverName")}
              label={t("general.serverName")}
              hint={t("general.serverName.hint")}
              value={draft.serverName}
              error={err("serverName")}
              onChange={(v) => edit((d) => ({ ...d, serverName: v }))}
            />
            <div className="flex flex-col gap-1">
              <TextField
                id={fid("dateFormat")}
                label={t("general.dateFormat")}
                hint={t("general.dateFormat.hint")}
                value={draft.dateFormat}
                error={err("dateFormat")}
                onChange={(v) => edit((d) => ({ ...d, dateFormat: v }))}
              />
              <p className="flex items-center gap-1 text-xs text-muted-foreground" aria-live="polite">
                <CalendarClock aria-hidden="true" className="size-3" />
                {preview !== undefined ? t("general.dateFormat.preview", { example: preview }) : t("general.dateFormat.noPreview")}
              </p>
            </div>
            <TextField
              id={fid("upload")}
              label={t("general.uploadMax")}
              hint={t("general.uploadMax.hint")}
              value={draft.fileUploadMaxSizeMb}
              inputMode="numeric"
              error={err("fileUploadMaxSizeMb")}
              onChange={(v) => edit((d) => ({ ...d, fileUploadMaxSizeMb: v }))}
            />
            <SwitchField
              id={fid("offline")}
              label={t("general.offline")}
              hint={t("general.offline.hint")}
              checked={draft.offlineMode}
              onChange={(v) => edit((d) => ({ ...d, offlineMode: v }))}
            />
          </div>
        </FormSectionCard>

        <div className="flex flex-col gap-4">
          <FormSectionCard icon={FolderDown} title={t("general.folderDownload")} description={t("general.folderDownload.description")}>
            <div className="flex flex-col gap-4">
              <SwitchField
                id={fid("fdEnabled")}
                label={t("general.folderDownload.enabled")}
                checked={fd.enabled}
                onChange={(v) => edit((d) => ({ ...d, folderDownload: { ...d.folderDownload, enabled: v } }))}
              />
              <SwitchField
                id={fid("fdAnon")}
                label={t("general.folderDownload.anonymous")}
                hint={t("general.folderDownload.anonymous.hint")}
                checked={fd.enabledForAnonymous}
                disabled={!fd.enabled}
                onChange={(v) => edit((d) => ({ ...d, folderDownload: { ...d.folderDownload, enabledForAnonymous: v } }))}
              />
              <div className="grid gap-4 sm:grid-cols-3">
                <TextField
                  id={fid("fdSize")}
                  label={t("general.folderDownload.maxSize")}
                  value={fd.maxDownloadSizeMb}
                  inputMode="numeric"
                  disabled={!fd.enabled}
                  error={err("maxDownloadSizeMb")}
                  onChange={(v) => edit((d) => ({ ...d, folderDownload: { ...d.folderDownload, maxDownloadSizeMb: v } }))}
                />
                <TextField
                  id={fid("fdFiles")}
                  label={t("general.folderDownload.maxFiles")}
                  value={fd.maxFiles}
                  inputMode="numeric"
                  disabled={!fd.enabled}
                  error={err("maxFiles")}
                  onChange={(v) => edit((d) => ({ ...d, folderDownload: { ...d.folderDownload, maxFiles: v } }))}
                />
                <TextField
                  id={fid("fdConc")}
                  label={t("general.folderDownload.concurrent")}
                  value={fd.maxConcurrentRequests}
                  inputMode="numeric"
                  disabled={!fd.enabled}
                  error={err("maxConcurrentRequests")}
                  onChange={(v) => edit((d) => ({ ...d, folderDownload: { ...d.folderDownload, maxConcurrentRequests: v } }))}
                />
              </div>
            </div>
          </FormSectionCard>

          <FormSectionCard icon={Trash2} title={t("general.trash")} description={t("general.trash.description")}>
            <div className="flex flex-col gap-4">
              <SwitchField
                id={fid("tcEnabled")}
                label={t("general.trash.enabled")}
                checked={tc.enabled}
                onChange={(v) => edit((d) => ({ ...d, trashcan: { ...d.trashcan, enabled: v } }))}
              />
              <TextField
                id={fid("tcDays")}
                label={t("general.trash.retention")}
                hint={t("general.trash.retention.hint")}
                value={tc.retentionPeriodDays}
                inputMode="numeric"
                disabled={!tc.enabled}
                error={err("retentionPeriodDays")}
                onChange={(v) => edit((d) => ({ ...d, trashcan: { ...d.trashcan, retentionPeriodDays: v } }))}
              />
              <SwitchField
                id={fid("tcPerm")}
                label={t("general.trash.permDeletes")}
                hint={t("general.trash.permDeletes.hint")}
                checked={tc.allowPermDeletes}
                disabled={!tc.enabled}
                onChange={(v) => edit((d) => ({ ...d, trashcan: { ...d.trashcan, allowPermDeletes: v } }))}
              />
            </div>
          </FormSectionCard>
        </div>

        <FormSectionCard icon={ImageIcon} title={t("general.look")} description={t("general.look.description")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={fid("logo")}
              label={t("general.logo")}
              hint={t("general.logo.hint")}
              value={draft.logo.startsWith("data:") ? t("general.logo.embedded") : draft.logo}
              readOnly={draft.logo.startsWith("data:")}
              inputMode="url"
              error={err("logo")}
              onChange={(v) => edit((d) => ({ ...d, logo: v }))}
            />
            <FileUpload
              onUpload={onLogo}
              accept={{ "image/*": [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp"] }}
              multiple={false}
              removable={false}
              label={t("general.logo.drop")}
              hint={t("general.logo.dropHint", { max: MAX_LOGO_BYTES / 1024 })}
              labels={{
                pending: t("general.logo.status.pending"),
                uploading: t("general.logo.status.reading"),
                done: t("general.logo.status.done"),
                error: t("general.logo.status.error"),
              }}
            />
            {draft.logo && !problems.logo ? (
              <div className="flex items-center gap-4">
                <img src={draft.logo} alt={t("general.logo.preview")} className="max-h-12 max-w-48 rounded border bg-muted object-contain p-1" />
                <Button type="button" variant="outline" size="sm" onClick={() => edit((d) => ({ ...d, logo: "" }))}>
                  <X aria-hidden="true" />
                  {t("general.logo.remove")}
                </Button>
              </div>
            ) : !draft.logo ? (
              <p className="text-sm text-muted-foreground">{t("general.logo.none")}</p>
            ) : null}
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Megaphone} title={t("general.messages")} description={t("general.messages.description")}>
          <div className="flex flex-col gap-4">
            <Group title={t("general.banner")}>
              <SwitchField
                id={fid("smEnabled")}
                label={t("general.banner.enabled")}
                checked={sm.enabled}
                onChange={(v) => edit((d) => ({ ...d, systemMessage: { ...d.systemMessage, enabled: v } }))}
              />
              {sm.enabled ? (
                <>
                  <div className="grid gap-4 sm:grid-cols-[1fr_auto]">
                    <TextField
                      id={fid("smTitle")}
                      label={t("general.banner.title")}
                      value={sm.title}
                      error={err("messageTitle")}
                      onChange={(v) => edit((d) => ({ ...d, systemMessage: { ...d.systemMessage, title: v } }))}
                    />
                    <div className="flex items-end gap-2">
                      <TextField
                        id={fid("smColor")}
                        label={t("general.banner.color")}
                        value={sm.titleColor}
                        error={err("titleColor")}
                        onChange={(v) => edit((d) => ({ ...d, systemMessage: { ...d.systemMessage, titleColor: v } }))}
                      />
                      <span
                        aria-hidden="true"
                        className="mb-2 inline-block size-6 shrink-0 rounded border"
                        style={problems.titleColor ? undefined : { backgroundColor: sm.titleColor.trim() }}
                      />
                    </div>
                  </div>
                  <TextField
                    id={fid("smMessage")}
                    label={t("general.banner.message")}
                    value={sm.message}
                    multiline
                    onChange={(v) => edit((d) => ({ ...d, systemMessage: { ...d.systemMessage, message: v } }))}
                  />
                  <SwitchField
                    id={fid("smAll")}
                    label={t("general.banner.allPages")}
                    hint={t("general.banner.allPages.hint")}
                    checked={sm.showOnAllPages}
                    onChange={(v) => edit((d) => ({ ...d, systemMessage: { ...d.systemMessage, showOnAllPages: v } }))}
                  />
                </>
              ) : null}
            </Group>
            <Group title={t("general.login")}>
              <SwitchField
                id={fid("lmEnabled")}
                label={t("general.login.enabled")}
                checked={lm.enabled}
                onChange={(v) => edit((d) => ({ ...d, loginMessage: { ...d.loginMessage, enabled: v } }))}
              />
              {lm.enabled ? (
                <TextField
                  id={fid("lmMessage")}
                  label={t("general.login.message")}
                  hint={t("general.login.message.hint")}
                  value={lm.message}
                  multiline
                  error={err("loginMessage")}
                  onChange={(v) => edit((d) => ({ ...d, loginMessage: { ...d.loginMessage, message: v } }))}
                />
              ) : null}
            </Group>
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Repeat} title={t("general.replication")} description={t("general.replication.description")}>
          <div className="flex flex-col gap-2">
            <SwitchField
              id={fid("blockPush")}
              label={t("general.replication.push")}
              checked={draft.replications.blockPushReplications}
              onChange={(v) => edit((d) => ({ ...d, replications: { ...d.replications, blockPushReplications: v } }))}
            />
            <SwitchField
              id={fid("blockPull")}
              label={t("general.replication.pull")}
              checked={draft.replications.blockPullReplications}
              onChange={(v) => edit((d) => ({ ...d, replications: { ...d.replications, blockPullReplications: v } }))}
            />
          </div>
        </FormSectionCard>
      </div>

      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}

      <SaveBar
        label={t("general.bar")}
        dirty={dirty}
        pending={save.isPending}
        saveLabel={t("general.save")}
        status={dirty ? (tried && invalid ? t("general.invalid", { count: Object.keys(problems).length }) : t("settings.unsaved")) : done}
        onDiscard={() => {
          save.reset();
          setTried(false);
          setDraft(generalDraft(stored));
        }}
      />
    </form>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <fieldset className="flex flex-col gap-3">
      <legend className="mb-1 text-sm font-semibold">{title}</legend>
      {children}
    </fieldset>
  );
}
