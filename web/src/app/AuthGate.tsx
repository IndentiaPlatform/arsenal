import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { Navigate, useLocation } from "react-router";
import { ApiError, queries } from "../api";
import { Loading, ErrorState } from "../components/State";
import { loginPath } from "../session/next";
import { useSessionKeeper } from "../session/useSessionKeeper";

function SessionKeeper() {
  useSessionKeeper();
  return null;
}

/** Renders children only for a signed-in user; otherwise redirects to /login?next=. */
export function AuthGate({ children }: { children: ReactNode }) {
  const location = useLocation();
  const me = useQuery(queries.me());
  if (me.isPending) return <Loading />;
  if (me.isError) {
    if (me.error instanceof ApiError && me.error.status === 401) {
      return <Navigate to={loginPath(location.pathname + location.search + location.hash)} replace />;
    }
    return <ErrorState error={me.error} onRetry={() => me.refetch()} />;
  }
  return (
    <>
      <SessionKeeper />
      {children}
    </>
  );
}
