import { useState } from "react";
import { Link } from "react-router";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";

export const ONBOARDING_KEY = "arsenal.onboarding.dismissed";

function isDismissed(): boolean {
  try {
    return globalThis.localStorage?.getItem(ONBOARDING_KEY) === "1";
  } catch {
    return false;
  }
}

type Step = { key: MessageKey; to: string; done: boolean };

/**
 * First-run checklist for admins: create a repository, add users, set the
 * base URL. It stays until dismissed on this device.
 */
export function GetStartedCard({ hasRepositories }: { hasRepositories: boolean }) {
  const { t } = useI18n();
  const [dismissed, setDismissed] = useState(isDismissed);
  if (dismissed) return null;

  const steps: Step[] = [
    { key: "onboarding.step.repository", to: "/admin/repositories", done: hasRepositories },
    { key: "onboarding.step.users", to: "/admin/users", done: false },
    { key: "onboarding.step.baseUrl", to: "/admin/settings", done: false },
  ];
  const dismiss = () => {
    try {
      globalThis.localStorage?.setItem(ONBOARDING_KEY, "1");
    } catch {
      /* storage unavailable: hide for this visit only */
    }
    setDismissed(true);
  };

  return (
    <Card role="region" aria-labelledby="get-started-title">
      <CardHeader>
        <CardTitle id="get-started-title" role="heading" aria-level={2}>
          {t("onboarding.title")}
        </CardTitle>
        <CardDescription>{t("onboarding.description")}</CardDescription>
        <CardAction>
          <Button variant="ghost" size="sm" onClick={dismiss}>
            {t("onboarding.dismiss")}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <ol className="flex flex-wrap gap-x-8 gap-y-3">
          {steps.map((s, i) => (
            <li key={s.key} className="flex items-center gap-3 text-sm">
              <span className="w-5 text-muted-foreground tabular-nums">{i + 1}.</span>
              <Link to={s.to} className="text-primary hover:underline">
                {t(s.key)}
              </Link>
              {s.done ? <Badge variant="secondary">{t("onboarding.done")}</Badge> : null}
            </li>
          ))}
        </ol>
      </CardContent>
    </Card>
  );
}
