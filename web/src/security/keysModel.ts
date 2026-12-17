/**
 * Pure helpers of the keys and certificates page (task 9.4): checks of names
 * and pasted key material, expiry states and the counts of the overview.
 */
import type { KeyPair, KeyPairCreate } from "../api";

export type KeysTab = "signing" | "pairs" | "trusted" | "certificates";
export const KEYS_TABS: readonly KeysTab[] = ["signing", "pairs", "trusted", "certificates"];
export const keysTab = (raw: string | null): KeysTab => (KEYS_TABS as readonly string[]).includes(raw ?? "") ? (raw as KeysTab) : "signing";

/** Names and aliases: a letter or digit first, then letters, digits, `.`, `_` and `-` (at most 64). */
const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
export type NameProblem = "required" | "invalid" | "duplicate";
export function nameProblem(raw: string, taken: readonly string[]): NameProblem | undefined {
  const v = raw.trim();
  if (!v) return "required";
  if (!NAME.test(v)) return "invalid";
  if (taken.some((t) => t.toLowerCase() === v.toLowerCase())) return "duplicate";
  return undefined;
}

const block = (text: string, label: RegExp) => new RegExp(`-----BEGIN ${label.source}-----[\\s\\S]+?-----END ${label.source}-----`).test(text);
export const PGP_PUBLIC = /PGP PUBLIC KEY BLOCK/;
export const PGP_PRIVATE = /PGP PRIVATE KEY BLOCK/;
export const PEM_PUBLIC = /(?:RSA )?PUBLIC KEY/;
export const PEM_PRIVATE = /(?:RSA |EC |ENCRYPTED )?PRIVATE KEY/;
export const PEM_CERTIFICATE = /CERTIFICATE/;

export type MaterialProblem = "required" | "format";
/** `kinds`: the armour blocks the field accepts; one of them must be present. */
export function materialProblem(raw: string, kinds: readonly RegExp[]): MaterialProblem | undefined {
  if (!raw.trim()) return "required";
  return kinds.some((k) => block(raw, k)) ? undefined : "format";
}

/** A client certificate PEM holds the certificate and its private key. */
export type CertificateProblem = MaterialProblem | "noKey";
export function certificateProblem(raw: string): CertificateProblem | undefined {
  if (!raw.trim()) return "required";
  if (!block(raw, PEM_CERTIFICATE)) return "format";
  if (!block(raw, PEM_PRIVATE)) return "noKey";
  return undefined;
}

export type PairDraft = { pairName: string; pairType: "GPG" | "RSA"; alias: string; publicKey: string; privateKey: string; passphrase: string };
export const pairDraft = (): PairDraft => ({ pairName: "", pairType: "GPG", alias: "", publicKey: "", privateKey: "", passphrase: "" });
export type PairProblems = { pairName?: NameProblem; alias?: NameProblem; publicKey?: MaterialProblem; privateKey?: MaterialProblem };

export function pairProblems(d: PairDraft, existing: readonly KeyPair[]): PairProblems {
  const gpg = d.pairType === "GPG";
  const p: PairProblems = {
    pairName: nameProblem(d.pairName, existing.map((k) => k.pairName)),
    alias: nameProblem(d.alias, existing.map((k) => k.alias ?? "").filter(Boolean)),
    publicKey: materialProblem(d.publicKey, [gpg ? PGP_PUBLIC : PEM_PUBLIC]),
    privateKey: materialProblem(d.privateKey, [gpg ? PGP_PRIVATE : PEM_PRIVATE]),
  };
  return Object.fromEntries(Object.entries(p).filter(([, v]) => v)) as PairProblems;
}
export const hasProblems = (p: object) => Object.keys(p).length > 0;

export function pairBody(d: PairDraft): KeyPairCreate {
  const body: KeyPairCreate = {
    pairName: d.pairName.trim(),
    pairType: d.pairType,
    alias: d.alias.trim(),
    publicKey: d.publicKey.trim(),
    privateKey: d.privateKey.trim(),
  };
  if (d.passphrase) body.passphrase = d.passphrase;
  return body;
}

/** Repository keys as the repository editor accepts them. */
export const repoKeyProblem = (raw: string): "required" | "invalid" | undefined =>
  !raw.trim() ? "required" : /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(raw.trim()) ? undefined : "invalid";

/** ISO text or epoch milliseconds (numbers or digit strings) to a date; `undefined` when absent or unreadable. */
export function toDate(v: string | number | undefined | null): Date | undefined {
  if (v === undefined || v === null || v === "") return undefined;
  const d = typeof v === "number" || /^\d+$/.test(v) ? new Date(Number(v)) : new Date(v);
  return Number.isNaN(d.getTime()) ? undefined : d;
}

export type Expiry = "expired" | "soon" | "valid" | "unknown";
/** Days before the end of validity from which a key or certificate counts as expiring soon. */
export const SOON_DAYS = 30;
export function expiryOf(until: string | number | undefined | null, now: Date): Expiry {
  const d = toDate(until);
  if (!d) return "unknown";
  if (d.getTime() <= now.getTime()) return "expired";
  return d.getTime() - now.getTime() <= SOON_DAYS * 86_400_000 ? "soon" : "valid";
}

/** Read a dropped key or certificate file as text, refusing binaries and large files. */
export const MAX_KEY_FILE_BYTES = 64 * 1024;
export async function readKeyFile(file: File): Promise<string> {
  if (file.size > MAX_KEY_FILE_BYTES) throw new RangeError("tooLarge");
  const text = await file.text();
  if (!text.includes("-----BEGIN ")) throw new TypeError("notArmored");
  return text;
}
