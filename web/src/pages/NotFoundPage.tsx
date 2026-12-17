import { Link } from "react-router";
import { PageTitle } from "../components/State";
import { useI18n } from "../i18n/i18n";

export function NotFoundPage() {
  const { t } = useI18n();
  return (
    <section>
      <PageTitle>{t("notFound.title")}</PageTitle>
      <Link to="/" className="text-primary hover:underline">
        {t("nav.overview")}
      </Link>
    </section>
  );
}
