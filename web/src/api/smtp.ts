/**
 * The backend's own mail test call (backend/src/api/handlers/smtp.rs, mounted
 * at /api/v1/admin/smtp, admins only): sends one test message through the
 * server's mail settings and answers `{success, message}`; a refusal by the
 * mail server comes back as 502 with the server's reply.
 */
import { request } from "./http";

export type SmtpTestResult = { success: boolean; message: string };

export const smtpPaths = { test: "/api/v1/admin/smtp/test" } as const;

export const smtp = {
  test: (to: string) => request<SmtpTestResult>(smtpPaths.test, { method: "POST", body: { to } }),
};
