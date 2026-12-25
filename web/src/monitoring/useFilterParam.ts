import { useSearchParams } from "react-router";

/** The `?q=` filter text of a page and a setter that replaces the history entry. */
export function useFilterParam(): [string, (value: string) => void] {
  const [params, setParams] = useSearchParams();
  const set = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        return p;
      },
      { replace: true },
    );
  return [params.get("q") ?? "", set];
}
