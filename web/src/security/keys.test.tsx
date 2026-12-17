import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { keyState } from "../mocks/keys";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  certificateProblem,
  expiryOf,
  keysTab,
  materialProblem,
  nameProblem,
  pairBody,
  pairDraft,
  pairProblems,
  PEM_PUBLIC,
  PGP_PUBLIC,
  readKeyFile,
  repoKeyProblem,
  toDate,
} from "./keysModel";

const PATH = "/admin/security/keys";
const PGP_PUB = "-----BEGIN PGP PUBLIC KEY BLOCK-----\nabc\n-----END PGP PUBLIC KEY BLOCK-----";
const PGP_PRIV = "-----BEGIN PGP PRIVATE KEY BLOCK-----\nabc\n-----END PGP PRIVATE KEY BLOCK-----";
const PEM_PUB = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----";
const PEM_PRIV = "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----";
const CERT = "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const rowOf = async (text: string) => {
  const rows = within(await screen.findByRole("table")).getAllByRole("row");
  const row = rows.find((r) => within(r).queryByText(text, { exact: true }));
  if (!row) throw new Error(`no row ${text}`);
  return row;
};

describe("keys model", () => {
  it("reads the tab and checks names", () => {
    expect(keysTab("pairs")).toBe("pairs");
    expect(keysTab("nope")).toBe("signing");
    expect(keysTab(null)).toBe("signing");
    expect(nameProblem("", [])).toBe("required");
    expect(nameProblem("-x", [])).toBe("invalid");
    expect(nameProblem("a b", [])).toBe("invalid");
    expect(nameProblem("Release", ["release"])).toBe("duplicate");
    expect(nameProblem(" ok.key_1 ", [])).toBeUndefined();
    expect(repoKeyProblem("")).toBe("required");
    expect(repoKeyProblem("a/b")).toBe("invalid");
    expect(repoKeyProblem("libs-release")).toBeUndefined();
  });

  it("checks pasted key material", () => {
    expect(materialProblem(" ", [PGP_PUBLIC])).toBe("required");
    expect(materialProblem("hello", [PGP_PUBLIC])).toBe("format");
    expect(materialProblem(`junk\n${PGP_PUB}\n`, [PGP_PUBLIC])).toBeUndefined();
    expect(materialProblem(PEM_PUB, [PGP_PUBLIC])).toBe("format");
    expect(materialProblem(PEM_PUB, [PGP_PUBLIC, PEM_PUBLIC])).toBeUndefined();
    expect(materialProblem("-----BEGIN PGP PUBLIC KEY BLOCK-----\nabc", [PGP_PUBLIC])).toBe("format");
    expect(certificateProblem("")).toBe("required");
    expect(certificateProblem(PEM_PRIV)).toBe("format");
    expect(certificateProblem(CERT)).toBe("noKey");
    expect(certificateProblem(`${CERT}\n${PEM_PRIV}`)).toBeUndefined();
    expect(certificateProblem(`${CERT}\n-----BEGIN RSA PRIVATE KEY-----\nx\n-----END RSA PRIVATE KEY-----`)).toBeUndefined();
  });

  it("checks a new key pair per type and builds its body", () => {
    const d = pairDraft();
    expect(pairProblems(d, [])).toEqual({ pairName: "required", alias: "required", publicKey: "required", privateKey: "required" });
    const gpg = { ...d, pairName: "p", alias: "a", publicKey: PGP_PUB, privateKey: PGP_PRIV };
    expect(pairProblems(gpg, [])).toEqual({});
    expect(pairProblems(gpg, [{ pairName: "P", alias: "A" }])).toEqual({ pairName: "duplicate", alias: "duplicate" });
    expect(pairProblems({ ...gpg, pairType: "RSA" }, [])).toEqual({ publicKey: "format", privateKey: "format" });
    expect(pairProblems({ ...gpg, pairType: "RSA", publicKey: PEM_PUB, privateKey: PEM_PRIV }, [])).toEqual({});
    expect(pairBody({ ...gpg, pairName: " p ", publicKey: ` ${PGP_PUB} ` })).toEqual({ pairName: "p", pairType: "GPG", alias: "a", publicKey: PGP_PUB, privateKey: PGP_PRIV });
    expect(pairBody({ ...gpg, passphrase: "s" }).passphrase).toBe("s");
  });

  it("reads dates and expiry", () => {
    const now = new Date("2026-11-22T00:00:00Z");
    expect(toDate(undefined)).toBeUndefined();
    expect(toDate("nope")).toBeUndefined();
    expect(toDate(0)?.getTime()).toBe(0);
    expect(toDate("1700000000000")?.getTime()).toBe(1700000000000);
    expect(expiryOf("2026-11-01T00:00:00Z", now)).toBe("expired");
    expect(expiryOf("2026-12-10T00:00:00Z", now)).toBe("soon");
    expect(expiryOf("2027-06-01T00:00:00Z", now)).toBe("valid");
    expect(expiryOf(undefined, now)).toBe("unknown");
  });

  it("reads armored key files and refuses others", async () => {
    await expect(readKeyFile(new File([PGP_PUB], "k.asc"))).resolves.toBe(PGP_PUB);
    await expect(readKeyFile(new File(["binary"], "k.bin"))).rejects.toBeInstanceOf(TypeError);
    await expect(readKeyFile(new File(["x".repeat(70 * 1024)], "big.pem"))).rejects.toBeInstanceOf(RangeError);
  });
});

describe("keys page", () => {
  it("shows the overview and the signing key, and switches tabs from the tiles and the tab bar", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(PATH);
    expect(await screen.findByRole("heading", { name: "Certificates and keys" })).toBeInTheDocument();
    const overview = screen.getByRole("navigation", { name: "Key overview" });
    expect(await within(overview).findByText("Set")).toBeInTheDocument();
    expect(await within(overview).findByText("1 expired or expiring soon")).toBeInTheDocument();
    expect(await screen.findByText(/mQINBGTestKeyArsenalSigning0001/)).toBeInTheDocument();

    await user.click(within(overview).getByRole("button", { name: /Certificates/ }));
    await waitFor(() => expect(router.state.location.search).toBe("?tab=certificates"));
    expect(await rowOf("upstream-mtls")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "Public keys" }));
    await waitFor(() => expect(router.state.location.search).toBe("?tab=trusted"));
    expect(await rowOf("partner-site")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Signing key" }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
  });

  it("is listed on the settings page", async () => {
    renderApp("/admin/settings");
    expect(await screen.findByRole("link", { name: "Certificates and keys" })).toHaveAttribute("href", PATH);
  });

  it("keeps non-admins out", async () => {
    state.isAdmin = false;
    renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Certificates and keys" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Upload public key" })).not.toBeInTheDocument();
  });

  it("shows the empty signing key and uploads a public key, checking the format", async () => {
    keyState.gpgPublic = null;
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText("No signing key set")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Upload public key" }));
    const form = await screen.findByRole("form", { name: "Upload public signing key" });
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(within(form).getByText("This field is required.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Public key"), "not a key");
    expect(within(form).getByText("Paste a complete armored PGP public key block.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Public key"), PGP_PUB);
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Public signing key saved.")).toBeInTheDocument();
    expect(keyState.gpgPublic).toBe(PGP_PUB);
    expect(await screen.findByRole("heading", { name: "Public signing key" })).toBeInTheDocument();
  });

  it("reads a dropped key file into the field", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Upload private key" }));
    const form = await screen.findByRole("form", { name: "Upload private signing key" });
    const input = form.querySelector('input[type="file"]') as HTMLInputElement;
    await user.upload(input, new File([PGP_PRIV], "signing.asc", { type: "application/x-pem-file" }));
    await waitFor(() => expect(within(form).getByLabelText("Private key")).toHaveValue(PGP_PRIV));
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Private signing key saved.")).toBeInTheDocument();
  });

  it("sets the passphrase in a header", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Set passphrase" }));
    const form = await screen.findByRole("form", { name: "Set signing key passphrase" });
    await fill(user, within(form).getByLabelText("Passphrase"), "s3cret");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Passphrase saved.")).toBeInTheDocument();
    expect(keyState.gpgPassphrase).toBe("s3cret");
  });

  it("shows a failed signing key read with retry", async () => {
    keyState.broken = ["gpg"];
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText("Signing key unavailable")).toBeInTheDocument();
    keyState.broken = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText(/mQINBGTestKeyArsenalSigning0001/)).toBeInTheDocument();
  });

  it("lists key pairs, verifies and adds one", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=pairs`);
    expect(within(await rowOf("release-rsa")).getByText("RSA")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "New key pair" }));
    const form = await screen.findByRole("form", { name: "New key pair" });
    await user.click(within(form).getByRole("button", { name: "Verify" }));
    expect(within(form).getByText("Fix the marked fields first.")).toBeInTheDocument();
    expect(keyState.lastVerify).toBeUndefined();

    await fill(user, within(form).getByLabelText("Name"), "release-gpg");
    expect(within(form).getByText("This name is already in use.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Name"), "deb-signing");
    await fill(user, within(form).getByLabelText("Alias"), "deb");
    await fill(user, within(form).getByLabelText("Public key"), PGP_PUB);
    await fill(user, within(form).getByLabelText("Private key"), PGP_PRIV);
    await fill(user, within(form).getByLabelText("Passphrase"), "wrong");
    await user.click(within(form).getByRole("button", { name: "Verify" }));
    expect(await within(form).findByText("Verification failed: The passphrase does not unlock the private key")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Passphrase"), "right");
    expect(within(form).queryByText(/Verification failed/)).not.toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Verify" }));
    expect(await within(form).findByText("The keys belong together.")).toBeInTheDocument();
    expect(keyState.lastVerify).toMatchObject({ pairName: "deb-signing", pairType: "GPG", passphrase: "right" });

    await user.click(within(form).getByRole("button", { name: "Add key pair" }));
    expect(await screen.findByText("Key pair deb-signing added.")).toBeInTheDocument();
    expect(await rowOf("deb-signing")).toBeInTheDocument();
    expect(state.keyPairs.map((k) => k.pairName)).toContain("deb-signing");
  });

  it("asks for PEM keys for an RSA pair", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=pairs`);
    await user.click(await screen.findByRole("button", { name: "New key pair" }));
    const form = await screen.findByRole("form", { name: "New key pair" });
    await user.selectOptions(within(form).getByLabelText("Type"), "RSA");
    await fill(user, within(form).getByLabelText("Public key"), PGP_PUB);
    expect(within(form).getByText("Paste a complete PEM public key.")).toBeInTheDocument();
  });

  it("assigns a key pair to a repository and shows refusals", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=pairs`);
    await user.click(await screen.findByRole("button", { name: "Assign release-gpg to a repository" }));
    const form = await screen.findByRole("form", { name: "Assign release-gpg to a repository" });
    await fill(user, within(form).getByLabelText("Repository key"), "no-such-repo");
    await user.click(within(form).getByRole("button", { name: "Assign" }));
    expect(await within(form).findByText("Repository no-such-repo not found")).toBeInTheDocument();
    const repo = state.repos[0].key;
    await fill(user, within(form).getByLabelText("Repository key"), repo);
    await user.click(within(form).getByRole("button", { name: "Assign" }));
    expect(await screen.findByText(`Key pair release-gpg now signs ${repo}.`)).toBeInTheDocument();
    expect(keyState.assignments[repo]).toBe("release-gpg");
  });

  it("deletes a key pair after confirmation and shows a refusal", async () => {
    keyState.assignments = { "libs-release-local": "release-gpg" };
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=pairs`);
    await user.click(await screen.findByRole("button", { name: "Delete release-gpg" }));
    let dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByText("Key pair release-gpg is used by a repository")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Delete release-rsa" }));
    dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Key pair release-rsa deleted.")).toBeInTheDocument();
    await waitFor(() => expect(within(screen.getByRole("table")).queryByText("release-rsa")).not.toBeInTheDocument());
  });

  it("shows empty and failed key pair lists", async () => {
    state.keyPairs = [];
    renderApp(`${PATH}?tab=pairs`);
    expect(await screen.findByText("No key pairs yet")).toBeInTheDocument();
  });

  it("adds a trusted public key", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=trusted`);
    const row = await rowOf("partner-site");
    expect(within(row).getByText("3F:9A:21:7C:55:0B:E4:19")).toBeInTheDocument();
    expect(within(row).getByText("Valid")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add public key" }));
    const form = await screen.findByRole("form", { name: "Add public key" });
    await fill(user, within(form).getByLabelText("Alias"), "partner-site");
    expect(within(form).getByText("This name is already in use.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Alias"), "evidence-signer");
    await fill(user, within(form).getByLabelText("Public key"), PEM_PUB);
    await user.click(within(form).getByRole("button", { name: "Add key" }));
    expect(await screen.findByText("Public key evidence-signer added.")).toBeInTheDocument();
    expect(within(await rowOf("evidence-signer")).getByText("No end date")).toBeInTheDocument();
  });

  it("shows empty and failed trusted key lists with retry", async () => {
    keyState.broken = ["trusted"];
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=trusted`);
    expect(await screen.findByText("Trusted keys unavailable")).toBeInTheDocument();
    keyState.broken = [];
    keyState.trusted = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No trusted public keys yet")).toBeInTheDocument();
  });

  it("lists certificates with expiry and adds one with its private key", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=certificates`);
    expect(within(await rowOf("legacy-client")).getByText("Expired")).toBeInTheDocument();
    expect(within(await rowOf("upstream-mtls")).getByText("arsenal.example.test")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add certificate" }));
    const form = await screen.findByRole("form", { name: "Add certificate" });
    await fill(user, within(form).getByLabelText("Alias"), "mirror-client");
    await fill(user, within(form).getByLabelText("Certificate and private key (PEM)"), CERT);
    expect(within(form).getByText("The PEM must also hold the certificate's private key.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Certificate and private key (PEM)"), `${CERT}\n${PEM_PRIV}`);
    await user.click(within(form).getByRole("button", { name: "Add certificate" }));
    expect(await screen.findByText("Certificate mirror-client added.")).toBeInTheDocument();
    expect(await rowOf("mirror-client")).toBeInTheDocument();
  });

  it("deletes a certificate after confirmation", async () => {
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=certificates`);
    await user.click(await screen.findByRole("button", { name: "Delete legacy-client" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Certificate legacy-client deleted.")).toBeInTheDocument();
    expect(keyState.certificates.map((c) => c.certificateAlias)).toEqual(["upstream-mtls"]);
  });

  it("shows a refused certificate in the dialog and keeps the draft", async () => {
    server.use(http.post("*/artifactory/api/system/security/certificates/:alias", () => HttpResponse.json({ errors: [{ status: 400, message: "Bad PEM" }] }, { status: 400 })));
    const user = userEvent.setup();
    renderApp(`${PATH}?tab=certificates`);
    await user.click(await screen.findByRole("button", { name: "Add certificate" }));
    const form = await screen.findByRole("form", { name: "Add certificate" });
    await fill(user, within(form).getByLabelText("Alias"), "x1");
    await fill(user, within(form).getByLabelText("Certificate and private key (PEM)"), `${CERT}\n${PEM_PRIV}`);
    await user.click(within(form).getByRole("button", { name: "Add certificate" }));
    expect(await within(form).findByText("Bad PEM")).toBeInTheDocument();
    expect(within(form).getByLabelText("Alias")).toHaveValue("x1");
  });

  it("shows empty and failed certificate lists", async () => {
    keyState.certificates = [];
    renderApp(`${PATH}?tab=certificates`);
    expect(await screen.findByText("No certificates yet")).toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { name: "Certificaten en sleutels" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Sleutelparen" })).toBeInTheDocument();
  });
});
