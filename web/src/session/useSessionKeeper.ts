import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import { loginPath } from "./next";
import { onSessionExpired, onSessionRenewed, refreshDelay, refreshSession } from "./session";

/**
 * Keeps a signed-in session alive: refreshes the access token shortly before
 * it expires and, when the session cannot be renewed, drops cached data and
 * sends the user to `/login?next=<here>`.
 */
export function useSessionKeeper() {
  const navigate = useNavigate();
  const location = useLocation();
  const qc = useQueryClient();
  const here = location.pathname + location.search;
  const [generation, setGeneration] = useState(0);

  useEffect(() => onSessionRenewed(() => setGeneration((g) => g + 1)), []);

  useEffect(() => {
    const delay = refreshDelay();
    if (delay === null) return;
    const id = setTimeout(() => void refreshSession(), delay);
    return () => clearTimeout(id);
  }, [generation]);

  useEffect(
    () =>
      onSessionExpired(() => {
        qc.clear();
        navigate(loginPath(here), { replace: true });
      }),
    [qc, navigate, here],
  );
}
