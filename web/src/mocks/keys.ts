/**
 * msw handlers and state for certificates and keys (task 9.4): the GPG signing
 * key, key pair changes, trusted keys and client certificates. The key pair
 * list itself is in `handlers.ts` (the release bundle wizard reads it too).
 */
import { http, HttpResponse } from "msw";
import type { CertificateInfo, KeyPair, KeyPairCreate, TrustedKey } from "../api/types";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

export const MOCK_GPG_PUBLIC = "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nmQINBGTestKeyArsenalSigning0001\n=AbCd\n-----END PGP PUBLIC KEY BLOCK-----\n";

const seedTrusted = (): TrustedKey[] => [
  {
    kid: "a1b2c3d4",
    alias: "partner-site",
    fingerprint: "3F:9A:21:7C:55:0B:E4:19",
    issued_on: "2026-01-10T09:00:00Z",
    issued_by: "admin",
    valid_until: "2028-01-10T09:00:00Z",
  },
];
const seedCertificates = (): CertificateInfo[] => [
  {
    certificateAlias: "upstream-mtls",
    issuedTo: "arsenal.example.test",
    issuedBy: "Example Test CA",
    issuedOn: "2026-02-01T00:00:00Z",
    validUntil: "2027-02-01T00:00:00Z",
    fingerprint: "AA:BB:CC:DD:EE:FF:00:11",
  },
  {
    certificateAlias: "legacy-client",
    issuedTo: "legacy.example.test",
    issuedBy: "Example Test CA",
    issuedOn: "2024-01-01T00:00:00Z",
    validUntil: "2025-01-01T00:00:00Z",
    fingerprint: "11:22:33:44:55:66:77:88",
  },
];

export const keyState = {
  /** Armored system GPG public key; `null` = not set (404). */
  gpgPublic: MOCK_GPG_PUBLIC as string | null,
  gpgPrivateSet: true,
  gpgPassphrase: "" as string,
  trusted: seedTrusted(),
  certificates: seedCertificates(),
  /** `repoKey → pairName` set through `POST /api/v2/repositories/{key}/keyPairs`. */
  assignments: {} as Record<string, string>,
  /** Calls that answer 500: `gpg`, `trusted`, `certificates`. */
  broken: [] as string[],
  /** Last verify body. */
  lastVerify: undefined as KeyPairCreate | undefined,
};

export function resetKeyState() {
  keyState.gpgPublic = MOCK_GPG_PUBLIC;
  keyState.gpgPrivateSet = true;
  keyState.gpgPassphrase = "";
  keyState.trusted = seedTrusted();
  keyState.certificates = seedCertificates();
  keyState.assignments = {};
  keyState.broken = [];
  keyState.lastVerify = undefined;
}

const has = (text: string, label: string) => text.includes(`-----BEGIN ${label}-----`) && text.includes(`-----END ${label}-----`);

/** `host` is the shared mock state: the admin flag, the key pairs and the repositories. */
export function keyHandlers(host: { isAdmin: boolean; keyPairs: KeyPair[]; repos: { key: string }[] }) {
  const guard = () => (host.isAdmin ? undefined : err(403, "Only an administrator can manage keys"));
  return [
    // backend pending: GET /artifactory/api/gpg/key/public
    http.get("*/artifactory/api/gpg/key/public", () => {
      if (keyState.broken.includes("gpg")) return err(500, "Signing key unavailable");
      return keyState.gpgPublic ? new HttpResponse(keyState.gpgPublic, { headers: { "Content-Type": "text/plain" } }) : err(404, "No GPG public key");
    }),
    // backend pending: PUT /artifactory/api/gpg/key/public
    http.put("*/artifactory/api/gpg/key/public", async ({ request }) => {
      const g = guard();
      if (g) return g;
      const text = await request.text();
      if (!has(text, "PGP PUBLIC KEY BLOCK")) return err(400, "Not a GPG public key");
      keyState.gpgPublic = text;
      return new HttpResponse("Successfully configured the gpg public key", { status: 200 });
    }),
    // backend pending: PUT /artifactory/api/gpg/key/private
    http.put("*/artifactory/api/gpg/key/private", async ({ request }) => {
      const g = guard();
      if (g) return g;
      const text = await request.text();
      if (!has(text, "PGP PRIVATE KEY BLOCK")) return err(400, "Not a GPG private key");
      keyState.gpgPrivateSet = true;
      return new HttpResponse("Successfully configured the gpg private key", { status: 200 });
    }),
    // backend pending: PUT /artifactory/api/gpg/passphrase
    http.put("*/artifactory/api/gpg/passphrase", ({ request }) => {
      const g = guard();
      if (g) return g;
      keyState.gpgPassphrase = request.headers.get("X-GPG-PASSPHRASE") ?? "";
      return new HttpResponse(null, { status: 200 });
    }),
    // backend pending: POST /artifactory/api/security/keypair/verify
    http.post("*/artifactory/api/security/keypair/verify", async ({ request }) => {
      const g = guard();
      if (g) return g;
      const body = (await request.json()) as KeyPairCreate;
      keyState.lastVerify = body;
      if (body.passphrase === "wrong") return err(400, "The passphrase does not unlock the private key");
      return HttpResponse.json({ verified: true });
    }),
    // backend pending: POST /artifactory/api/security/keypair
    http.post("*/artifactory/api/security/keypair", async ({ request }) => {
      const g = guard();
      if (g) return g;
      const body = (await request.json()) as KeyPairCreate;
      if (host.keyPairs.some((k) => k.pairName === body.pairName)) return err(409, `Key pair ${body.pairName} already exists`);
      if (body.passphrase === "wrong") return err(400, "The passphrase does not unlock the private key");
      host.keyPairs = [...host.keyPairs, { pairName: body.pairName, pairType: body.pairType, alias: body.alias }];
      return new HttpResponse(null, { status: 201 });
    }),
    // backend pending: DELETE /artifactory/api/security/keypair/{name}
    http.delete("*/artifactory/api/security/keypair/:name", ({ params }) => {
      const g = guard();
      if (g) return g;
      const name = String(params.name);
      if (!host.keyPairs.some((k) => k.pairName === name)) return err(404, `Key pair ${name} not found`);
      if (Object.values(keyState.assignments).includes(name)) return err(409, `Key pair ${name} is used by a repository`);
      host.keyPairs = host.keyPairs.filter((k) => k.pairName !== name);
      return new HttpResponse(null, { status: 204 });
    }),
    // backend pending: POST /artifactory/api/v2/repositories/{key}/keyPairs
    http.post("*/artifactory/api/v2/repositories/:key/keyPairs", async ({ params, request }) => {
      const g = guard();
      if (g) return g;
      const key = String(params.key);
      const { pairName } = (await request.json()) as { pairName?: string };
      if (!host.repos.some((r) => r.key === key)) return err(404, `Repository ${key} not found`);
      if (!pairName || !host.keyPairs.some((k) => k.pairName === pairName)) return err(400, `Key pair ${pairName} not found`);
      keyState.assignments[key] = pairName;
      return new HttpResponse(null, { status: 200 });
    }),
    // backend pending: GET /artifactory/api/security/keys/trusted
    http.get("*/artifactory/api/security/keys/trusted", () => {
      if (keyState.broken.includes("trusted")) return err(500, "Trusted keys unavailable");
      return HttpResponse.json({ keys: keyState.trusted });
    }),
    // backend pending: POST /artifactory/api/security/keys/trusted
    http.post("*/artifactory/api/security/keys/trusted", async ({ request }) => {
      const g = guard();
      if (g) return g;
      const body = (await request.json()) as { alias?: string; public_key?: string };
      if (!body.alias || !body.public_key) return err(400, "Alias and public key are required");
      if (keyState.trusted.some((k) => k.alias === body.alias)) return err(409, `Alias ${body.alias} already exists`);
      const created: TrustedKey = {
        kid: `k${keyState.trusted.length + 1}`,
        alias: body.alias,
        fingerprint: "00:11:22:33",
        issued_on: "2026-11-01T00:00:00Z",
        issued_by: "admin",
      };
      keyState.trusted = [...keyState.trusted, created];
      return HttpResponse.json(created, { status: 201 });
    }),
    // backend pending: GET /artifactory/api/system/security/certificates
    http.get("*/artifactory/api/system/security/certificates", () => {
      const g = guard();
      if (g) return g;
      if (keyState.broken.includes("certificates")) return err(500, "Certificates unavailable");
      return HttpResponse.json(keyState.certificates);
    }),
    // backend pending: POST /artifactory/api/system/security/certificates/{alias}
    http.post("*/artifactory/api/system/security/certificates/:alias", async ({ params, request }) => {
      const g = guard();
      if (g) return g;
      const alias = String(params.alias);
      const pem = await request.text();
      if (!has(pem, "CERTIFICATE")) return err(400, "Not a PEM certificate");
      if (keyState.certificates.some((c) => c.certificateAlias === alias)) return err(409, `Certificate ${alias} already exists`);
      keyState.certificates = [
        ...keyState.certificates,
        { certificateAlias: alias, issuedTo: "new.example.test", issuedBy: "Example Test CA", issuedOn: "2026-11-01T00:00:00Z", validUntil: "2027-11-01T00:00:00Z", fingerprint: "FE:DC:BA:98" },
      ];
      return HttpResponse.json({ message: "The certificates were successfully added" });
    }),
    // backend pending: DELETE /artifactory/api/system/security/certificates/{alias}
    http.delete("*/artifactory/api/system/security/certificates/:alias", ({ params }) => {
      const g = guard();
      if (g) return g;
      const alias = String(params.alias);
      if (!keyState.certificates.some((c) => c.certificateAlias === alias)) return err(404, `Certificate ${alias} not found`);
      keyState.certificates = keyState.certificates.filter((c) => c.certificateAlias !== alias);
      return new HttpResponse(null, { status: 204 });
    }),
  ];
}
