import { Link, useLocation } from "react-router";
import { NativeOnly, PageTitle } from "../components/State";
import { useI18n } from "../i18n/i18n";

/** Pages of the standalone IndentiaDB runtime: the full registry has no route for them. */
const NATIVE_PAGES = /^\/(organizations|containers|container-builds|usage-logs|models|admin\/(supply-chain|jobs))(\/|$)/;

export function NotFoundPage() {
  const { t } = useI18n();
  const { pathname } = useLocation();
  if (NATIVE_PAGES.test(pathname)) return <NativeOnly />;
  return (
    <section>
      <PageTitle>{t("notFound.title")}</PageTitle>
      <Link to="/" className="text-primary hover:underline">
        {t("nav.overview")}
      </Link>
    </section>
  );
}
