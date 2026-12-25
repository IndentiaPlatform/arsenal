/**
 * Signing keys, key pairs, trusted public keys and client certificates
 * (`/artifactory/api/gpg/*`, `/artifactory/api/security/keypair*`,
 * `/artifactory/api/security/keys/trusted`, `/artifactory/api/system/security/certificates*`).
 * Read by the release bundle wizard (task 8.2) and managed on `/admin/security/keys` (task 9.4).
 */
import { ApiError, encodePath, request } from "./http";
import type { CertificateInfo, KeyPair, KeyPairCreate, TrustedKey } from "./types";

const enc = encodeURIComponent;

export const keyPairs = {
  /** Key pair names and types; the private keys are never sent. */
  list: (signal?: AbortSignal) =>
    request<KeyPair[] | { keyPairs?: KeyPair[] }>("/artifactory/api/security/keypair", { signal }).then((r) =>
      (Array.isArray(r) ? r : (r?.keyPairs ?? [])).filter((k) => k?.pairName),
    ),
  create: (body: KeyPairCreate) => request<unknown>("/artifactory/api/security/keypair", { method: "POST", body }),
  remove: (name: string) => request<unknown>(`/artifactory/api/security/keypair/${enc(name)}`, { method: "DELETE" }),
  /** Checks that the private key, public key and passphrase belong together, before the pair is stored. */
  verify: (body: KeyPairCreate) => request<unknown>("/artifactory/api/security/keypair/verify", { method: "POST", body }),
  /** Make a stored pair the signing key of one repository (body shape assumed: `{pairName}`). */
  assign: (repoKey: string, pairName: string) =>
    request<unknown>(`/artifactory/api/v2/repositories/${encodePath(repoKey)}/keyPairs`, { method: "POST", body: { pairName } }),
};

/** The system GPG signing key used for Debian, RPM and Alpine metadata. */
export const gpgKey = {
  /** The armored public key; `null` when none is set (404). */
  publicKey: (signal?: AbortSignal) =>
    request<string>("/artifactory/api/gpg/key/public", { signal, text: true }).catch((e: unknown) => {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }),
  setPublic: (armored: string) =>
    request<unknown>("/artifactory/api/gpg/key/public", { method: "PUT", body: armored, headers: { "Content-Type": "text/plain" } }),
  setPrivate: (armored: string) =>
    request<unknown>("/artifactory/api/gpg/key/private", { method: "PUT", body: armored, headers: { "Content-Type": "text/plain" } }),
  /** The passphrase travels in a header, never in a URL. */
  setPassphrase: (passphrase: string) =>
    request<unknown>("/artifactory/api/gpg/passphrase", { method: "PUT", headers: { "X-GPG-PASSPHRASE": passphrase } }),
};

export const trustedKeys = {
  list: (signal?: AbortSignal) =>
    request<{ keys?: TrustedKey[] } | TrustedKey[]>("/artifactory/api/security/keys/trusted", { signal }).then((r) =>
      (Array.isArray(r) ? r : (r?.keys ?? [])).filter((k) => k && (k.kid || k.alias)),
    ),
  add: (alias: string, publicKey: string) =>
    request<TrustedKey>("/artifactory/api/security/keys/trusted", { method: "POST", body: { alias, public_key: publicKey } }),
};

export const certificates = {
  list: (signal?: AbortSignal) =>
    request<CertificateInfo[]>("/artifactory/api/system/security/certificates", { signal }).then((r) =>
      (Array.isArray(r) ? r : []).filter((c) => c?.certificateAlias),
    ),
  /** The PEM holds the client certificate and its private key. */
  add: (alias: string, pem: string) =>
    request<unknown>(`/artifactory/api/system/security/certificates/${enc(alias)}`, {
      method: "POST",
      body: pem,
      headers: { "Content-Type": "text/plain" },
    }),
  remove: (alias: string) => request<unknown>(`/artifactory/api/system/security/certificates/${enc(alias)}`, { method: "DELETE" }),
};
