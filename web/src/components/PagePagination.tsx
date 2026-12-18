/**
 * Numbered pages kept in the URL (`?page=`, page 1 drops it): previous,
 * the page numbers and next, as real links so they open in a new tab too.
 */
import { ChevronLeft, ChevronRight } from "lucide-react";
import type { MouseEvent, ReactNode } from "react";
import { useSearchParams } from "react-router";
import { Pagination, PaginationContent, PaginationItem, PaginationLink } from "@indentia/ui/primitives/pagination";
import { useI18n } from "../i18n/i18n";

/** `replace` swaps the history entry instead of adding one (lists whose filters do the same). */
export function PagePagination({ page, pages, label, replace }: { page: number; pages: number; label: string; replace?: boolean }) {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  if (pages <= 1) return null;
  const withPage = (n: number) => {
    const p = new URLSearchParams(params);
    if (n > 1) p.set("page", String(n));
    else p.delete("page");
    return p;
  };
  const goTo = (n: number) => (e: MouseEvent) => {
    e.preventDefault();
    setParams(withPage(n), { replace });
  };
  const edge = (n: number, disabled: boolean, children: ReactNode) => (
    <PaginationItem>
      <PaginationLink
        size="default"
        href={`?${withPage(n).toString()}`}
        onClick={goTo(n)}
        aria-disabled={disabled}
        className={disabled ? "pointer-events-none opacity-50" : undefined}
        tabIndex={disabled ? -1 : undefined}
      >
        {children}
      </PaginationLink>
    </PaginationItem>
  );
  return (
    <Pagination aria-label={label}>
      <PaginationContent>
        {edge(
          page - 1,
          page === 1,
          <>
            <ChevronLeft aria-hidden="true" />
            {t("pagination.previous")}
          </>,
        )}
        {Array.from({ length: pages }, (_, i) => i + 1).map((n) => (
          <PaginationItem key={n}>
            <PaginationLink href={`?${withPage(n).toString()}`} onClick={goTo(n)} isActive={n === page} aria-label={t("pagination.page", { n })}>
              {n}
            </PaginationLink>
          </PaginationItem>
        ))}
        {edge(
          page + 1,
          page === pages,
          <>
            {t("pagination.next")}
            <ChevronRight aria-hidden="true" />
          </>,
        )}
      </PaginationContent>
    </Pagination>
  );
}
