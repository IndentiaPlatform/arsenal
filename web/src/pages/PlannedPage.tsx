import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { PageHeading } from "@indentia/ui/ops/shell";
import { useLocation } from "react-router";
import { activeItem } from "../app/nav";
import { useI18n } from "../i18n/i18n";

/** Placeholder for navigation targets whose page is built in a later task. */
export function PlannedPage() {
  const { t } = useI18n();
  const item = activeItem(useLocation().pathname);
  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={item ? t(item.key) : t("notFound.title")} />
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("planned.title")}</EmptyTitle>
          <EmptyDescription>{t("planned.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </section>
  );
}
