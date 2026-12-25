# OCI repository policies

In **Administration → Repositories**, open a hosted Docker repository. Under **Advanced → Container policy**, enter tag patterns, select whether signatures are required, and save the container policy. This action is independent of the other repository settings. Instance administrators can also read and replace the same configuration via `GET` and `PUT /artifactory/api/repositories/{key}/registry-policy`.

## Keep published tags fixed

```json
{
  "immutableTags": ["release-*", "v?.0", "stable"],
  "requireSignature": false,
  "trustedPublicKeys": []
}
```

A rule matches a whole tag, case sensitively, across all image names in the repository. `*` matches zero or more characters and `?` matches one. For example, `v?.0` matches `v2.0` and leaves `v12.0` writable. A repository accepts up to 64 patterns of at most 128 characters each. Use `*` to cover all tags, including tags used by automation.

The first publication is allowed. A repeat publication of the same digest is idempotent. The store rejects a change of digest, a rename or removal of a matching tag in the write transaction, including attempts through replication or cleanup. Deleting a digest that would remove a protected tag fails as a unit. Review retention and replication rules before enabling this option. To withdraw a protected version, explicitly change the policy first.

## Require verified images

1. Publish an image and sign the digest with a key managed by your signing service. Publish the Cosign simple-signing layer and signature annotation in the same repository using the conventional `sha256-<hex>.sig` tag or an OCI subject referrer. For a multi-platform image, sign the index and every image manifest clients can request.
2. In **Trusted public keys (PEM)**, paste the Cosign public key. Include the `BEGIN PUBLIC KEY` and `END PUBLIC KEY` lines. Keep private keys in the signing service. Up to eight keys can be active during rotation.
3. Enable **Require signed images** and save. Test a pull of a signed version by tag and digest, then test an unsigned version. The latter must return HTTP 403. During key rotation, install the new public key before removing the old key.

Arsenal verifies the requested manifest digest and the stored evidence bytes. Sigstore checks the signature over the exact payload with one of the configured public keys. The signed payload must identify a Cosign container image signature for the requested digest. A signature annotation alone does not grant access. Changing the trusted keys affects the next pull. The gate runs on manifest GET and HEAD, including resolution of a hosted member through a virtual repository. An unavailable policy store blocks the pull. Ordinary non-image attachments, such as a signature or SBOM, can be retrieved without recursive signing.

This policy applies to the hosted registry in the main Arsenal backend. Trust is scoped to the repository and signed digest. It does not evaluate keyless identities, Rekor proofs, arbitrary attestations, or remote proxy content. Signatures must be present on every serving site. Publish evidence before requiring it on existing content. To avoid a gap while signing, publish under a staging policy first. Evidence reads are bounded to 16 subject referrers plus the conventional tag, 32 candidate layers and 1 MiB per document.

# OCI-repositorybeleid

Open een lokale Docker-repository via **Beheer → Repositories**. Onder **Geavanceerd → Containerbeleid** kun je tags beschermen en handtekeningen verplichten. Klik op **Containerbeleid opslaan**. De overige repositoryinstellingen hebben een eigen opslagknop. Alleen een beheerder van de hele instantie kan dit beleid lezen of wijzigen via de bovenstaande API.

## Gepubliceerde tags vastzetten

Gebruik één patroon per regel. De regels gelden voor alle images in de repository. `*` staat voor nul of meer tekens en `?` voor één teken. Hoofdletters tellen mee. `v?.0` beschermt bijvoorbeeld `v2.0` en laat `v12.0` wijzigbaar. Je kunt maximaal 64 patronen van elk maximaal 128 tekens gebruiken. Met `*` bescherm je alle tags, inclusief die van automatisering.

De eerste publicatie is toegestaan. Opnieuw publiceren met dezelfde digest blijft mogelijk. Een beschermde tag kan niet worden hernoemd, verplaatst naar een andere digest of verwijderd. Dit geldt ook voor replicatie, opschoning en het verwijderen via digest. Controleer daarom eerst je opschoon- en replicatieregels.

## Ondertekende images verplichten

1. Publiceer het image en laat je ondertekenservice de digest ondertekenen. Plaats de Cosign simple-signing-laag met de handtekening in dezelfde repository onder `sha256-<hex>.sig` of als OCI-referrer. Onderteken bij meerdere platformen zowel de index als alle platformimages.
2. Vul bij **Vertrouwde openbare sleutels (PEM)** de openbare sleutel in, inclusief de begin- en eindregels. Bewaar privésleutels in de ondertekenservice. Maximaal acht openbare sleutels kunnen tegelijk actief zijn.
3. Schakel **Ondertekende images verplichten** in en sla het beleid op. Controleer een ondertekend image via tag en digest. Een niet-ondertekend image moet HTTP 403 opleveren. Voeg bij sleutelrotatie eerst de nieuwe sleutel toe.

Arsenal vergelijkt de digest met de inhoud en controleert met Sigstore of een vertrouwde sleutel de gevraagde digest heeft ondertekend. Deze controle geldt voor GET en HEAD van manifests, ook via een virtuele repository. Bij een onbereikbare beleidsopslag wordt de pull geweigerd. Gewone bijlagen zoals SBOM's en handtekeningen vereisen zelf geen handtekening.

Dit beleid geldt voor lokale repositories in de reguliere Arsenal-backend. Het vertrouwt de ondertekende digest binnen de repository. Keyless-identiteiten, Rekor-bewijzen, algemene attestaties en externe proxycontent vallen erbuiten. Zorg dat het bewijs op iedere site staat voordat je de verplichting inschakelt. Gebruik zo nodig eerst een staging-repository. Per controle leest Arsenal maximaal 16 referrers plus de gebruikelijke tag, 32 mogelijke lagen en 1 MiB per document.
