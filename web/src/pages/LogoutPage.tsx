import { useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { useNavigate } from "react-router";
import { auth } from "../api";
import { Loading } from "../components/State";
import { clearSession } from "../session/session";

/** Target of the shell's "sign out" link: POSTs the native logout, then goes to /login (without the automatic gateway sign-in). */
export function LogoutPage() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  useEffect(() => {
    let done = false;
    auth
      .logout()
      .catch(() => undefined)
      .finally(() => {
        if (done) return;
        clearSession();
        qc.clear();
        navigate("/login?signed_out=1", { replace: true });
      });
    return () => {
      done = true;
    };
  }, [qc, navigate]);
  return <Loading />;
}
