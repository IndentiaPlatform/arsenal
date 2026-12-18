---
title: Beheer
description: Wat beheerders in Arsenal regelen, in de webclient en op de server.
order: 0
---

# Beheer

Deze sectie is voor wie een Arsenal-instantie beheert: aanmelding koppelen, mensen toegang geven, achtergrondtaken volgen en het register in de gaten houden.

Arsenal heeft twee serverruntimes, elk met andere beheerschermen. Na het inloggen vraagt de webclient aan de server met welke runtime hij praat, en toont alleen de schermen die daarbij horen.

| Runtime | Wat het is | Beheer in de webclient |
| --- | --- | --- |
| **IndentiaDB (native)** | De huidige Arsenal-server. Accounts, rechten, sessies, taken en metadata staan in IndentiaDB. | Identiteitsproviders (alleen lezen), Mijn toegang, Taken, Toeleveringsketen en Modelhub. Accounts en rechten beheer je met de operator-CLI. |
| **Legacy-compatibiliteitsbackend** | De oudere generieke backend met PostgreSQL. | Volledige schermen voor gebruikers, groepen, permissies, rollen, tokens, webhooks, instellingen, onderhoud, opruimbeleid, monitoring en import/export. |

Tenzij een pagina iets anders zegt, gaat ze over de IndentiaDB-runtime. Wat alleen op de legacy-backend bestaat, staat er expliciet bij.

## Op de IndentiaDB-runtime

Beheerders zien deze items in de zijbalk:

| Groep | Item | Route |
| --- | --- | --- |
| Registry | Artefacten | `/` |
| Registry | Modelhub | `/admin/models` |
| Operaties | Toeleveringsketen | `/admin/supply-chain` |
| Operaties | Taken | `/admin/jobs` |
| Identiteit | Identiteitsproviders | `/admin/oidc` |
| Identiteit | Mijn toegang | `/profile` |

De groep Containers (Organisaties, Containerrepositories, Builds, Gebruikslog) staat beschreven bij [Containers](/docs/containers/index).

Elke andere URL toont **Niet beschikbaar op deze server**, met een link terug naar de artefacten. Dat is bewust: op deze runtime roept de client geen legacy-API's aan.

> **Let op:** Op de IndentiaDB-runtime gelden beheerdersrechten voor de hele instantie. Een gebruiker is beheerder of heeft expliciete rechten per repository. Rollen, groepen en projecten bestaan hier niet.

## Pagina's in deze sectie

- [Identiteitsproviders](/docs/administration/identity-providers): aanmelden met OpenID Connect en de redirect-URI.
- [Accounts en rechten](/docs/administration/accounts-and-access): accounts aanmaken, repositoryrechten instellen, sleutels roteren en accounts uitschakelen.
- [Toegangstokens](/docs/administration/access-tokens): accountsleutels op IndentiaDB, toegangstokens en hun verloop op de legacy-backend.
- [Mijn toegang](/docs/administration/my-access): wat elke gebruiker over het eigen account ziet.
- [Taken](/docs/administration/jobs): integriteitscontroles, inventarissen publiceren en rapporten in de wachtrij.
- [Monitoring en audit](/docs/administration/monitoring-and-audit): gereedheid, activiteitsregistratie en de monitoringschermen van de legacy-backend.
- [Instellingen en webhooks](/docs/administration/settings-and-webhooks): systeeminstellingen en webhooks van de legacy-backend.
- [Onderhoud en opruimen](/docs/administration/maintenance-and-cleanup): onderhoud, opruimbeleid, back-ups en import/export op de legacy-backend.

Voor de inrichting op de server (omgevingsvariabelen, TLS, back-ups) zie [Bedrijfsvoering](/docs/operations/index).
