/**
 * Self-service TOTP / 2FA management on `/profile`:
 * - Enable 2FA (`/api/v1/auth/totp/setup` -> `/enable` -> backup codes)
 * - Disable 2FA (`/api/v1/auth/totp/disable`)
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { ShieldCheck } from "lucide-react";
import { useState, type FormEvent } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { auth, queries, type CurrentUser, type TotpSetupResponse } from "../api";

export function TwoFactorSection({ user, onStatus }: { user: CurrentUser; onStatus: (msg: string) => void }) {
  const qc = useQueryClient();
  const [setupData, setSetupData] = useState<TotpSetupResponse | null>(null);
  const [backupCodes, setBackupCodes] = useState<string[] | null>(null);
  const [disableOpen, setDisableOpen] = useState(false);
  const [code, setCode] = useState("");

  const startSetup = useMutation({
    mutationFn: auth.totpSetup,
    onSuccess: (data) => {
      setCode("");
      setBackupCodes(null);
      setSetupData(data);
    },
  });

  const enable = useMutation({
    mutationFn: (c: string) => auth.totpEnable(c),
    onSuccess: async (res) => {
      setBackupCodes(res.backup_codes);
      await qc.invalidateQueries({ queryKey: queries.keys.me });
      onStatus("Two-factor authentication (TOTP) enabled.");
    },
  });

  const disable = useMutation({
    mutationFn: (c: string) => auth.totpDisable(c),
    onSuccess: async () => {
      setDisableOpen(false);
      setCode("");
      await qc.invalidateQueries({ queryKey: queries.keys.me });
      onStatus("Two-factor authentication (TOTP) disabled.");
    },
  });

  const submitEnable = (e: FormEvent) => {
    e.preventDefault();
    enable.mutate(code.trim());
  };

  const submitDisable = (e: FormEvent) => {
    e.preventDefault();
    disable.mutate(code.trim());
  };

  return (
    <FormSectionCard
      title="Two-factor authentication (TOTP)"
      description="Protect your account with an authenticator app in addition to your password or SSO."
      icon={ShieldCheck}
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2 text-sm">
          <span>Status:</span>
          <Badge variant={user.totp_enabled ? "default" : "secondary"}>
            {user.totp_enabled ? "Enabled" : "Disabled"}
          </Badge>
        </div>
        {user.totp_enabled ? (
          <Button type="button" variant="destructive" size="sm" onClick={() => { setCode(""); setDisableOpen(true); }}>
            Disable 2FA
          </Button>
        ) : (
          <Button type="button" size="sm" disabled={startSetup.isPending} onClick={() => startSetup.mutate()}>
            {startSetup.isPending ? "Preparing…" : "Enable 2FA"}
          </Button>
        )}
      </div>

      {startSetup.isError ? (
        <Alert variant="destructive" role="alert" className="mt-3">
          <AlertTitle>Could not start 2FA setup</AlertTitle>
          <AlertDescription>{startSetup.error.message}</AlertDescription>
        </Alert>
      ) : null}

      <Dialog open={setupData !== null} onOpenChange={(o) => { if (!o) { setSetupData(null); setBackupCodes(null); } }}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{backupCodes ? "Save your backup codes" : "Set up authenticator app"}</DialogTitle>
            <DialogDescription>
              {backupCodes
                ? "These recovery codes are shown once. Store them safely."
                : "Enter the secret key in your authenticator app and confirm with a 6-digit code."}
            </DialogDescription>
          </DialogHeader>
          {backupCodes ? (
            <div className="flex flex-col gap-3">
              <pre className="rounded-md border bg-muted p-3 font-mono text-xs leading-relaxed select-all">
                {backupCodes.join("\n")}
              </pre>
              <DialogFooter>
                <Button type="button" onClick={() => { setSetupData(null); setBackupCodes(null); }}>
                  Done
                </Button>
              </DialogFooter>
            </div>
          ) : (
            <form onSubmit={submitEnable} className="flex flex-col gap-4">
              {setupData ? (
                <div className="flex flex-col gap-2 rounded-md border bg-muted/50 p-3 text-xs">
                  <div className="font-medium text-muted-foreground">Secret key</div>
                  <code className="break-all font-mono text-sm select-all">{setupData.secret}</code>
                  <div className="font-medium text-muted-foreground pt-1">otpauth URI</div>
                  <code className="break-all font-mono text-[11px] select-all">{setupData.qr_code_url}</code>
                </div>
              ) : null}
              <Field>
                <FieldLabel htmlFor="profile-totp-enable">6-digit authenticator code</FieldLabel>
                <Input
                  id="profile-totp-enable"
                  inputMode="numeric"
                  autoComplete="one-time-code"
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  required
                />
              </Field>
              {enable.isError ? (
                <Alert variant="destructive" role="alert">
                  <AlertTitle>Verification failed</AlertTitle>
                  <AlertDescription>{enable.error.message}</AlertDescription>
                </Alert>
              ) : null}
              <DialogFooter>
                <Button type="button" variant="outline" onClick={() => setSetupData(null)}>Cancel</Button>
                <Button type="submit" disabled={enable.isPending || !code.trim()}>
                  {enable.isPending ? "Enabling…" : "Confirm and enable"}
                </Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>

      <Dialog open={disableOpen} onOpenChange={setDisableOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Disable two-factor authentication</DialogTitle>
            <DialogDescription>Enter a current 6-digit authenticator code or backup code to confirm.</DialogDescription>
          </DialogHeader>
          <form onSubmit={submitDisable} className="flex flex-col gap-4">
            <Field>
              <FieldLabel htmlFor="profile-totp-disable">Authenticator code</FieldLabel>
              <Input
                id="profile-totp-disable"
                inputMode="numeric"
                autoComplete="one-time-code"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                required
              />
            </Field>
            {disable.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertTitle>Could not disable 2FA</AlertTitle>
                <AlertDescription>{disable.error.message}</AlertDescription>
              </Alert>
            ) : null}
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setDisableOpen(false)}>Cancel</Button>
              <Button type="submit" variant="destructive" disabled={disable.isPending || !code.trim()}>
                {disable.isPending ? "Disabling…" : "Disable 2FA"}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </FormSectionCard>
  );
}
