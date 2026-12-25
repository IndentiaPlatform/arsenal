---
title: Docker en OCI op het volledige platform
description: Gebruik één HTTPS-adres, bescherm releases, configureer builds en herstel een vertraagde overdracht.
order: 0.5
---

# Docker en OCI op het volledige platform

Gebruik deze handleiding als je lokale, remote en virtuele repositories beheert onder [Beheer](/admin/repositories). De zelfstandige [native registry](/docs/containers/index) werkt met eigen organisaties en builds. Beide runtimes kunnen metadata in IndentiaDB opslaan.

## Publiceren en ophalen

1. Bewerk een Docker-repository. Schakel onder **Geavanceerd** het pad op de registryhost in en sla de routering op. Een bestaande connector kan actief blijven. De hostnaam voor de connector wijzigt alleen de instructies voor de client. De poort moet al bereikbaar zijn.
2. Kopieer de opdrachten uit **Set Me Up**. Publiceer via het pad van een lokale repository, bijvoorbeeld `registry.example.org/docker-hosted/team/app:v1`. Test het ophalen via de virtuele groep apart.
3. Gebruik voor automatisering een projectrobot met de benodigde rechten. In de Harbor v2-API is een project de sleutel van een Docker-repository. Een image mag een genest pad hebben zoals `team/app`. De API ondersteunt een selectie van bewerkingen voor projecten, repositories, artifacts, tags, labels en robots.
4. Stel bij het containerbeleid een patroon zoals `release-*` in om overschrijven te voorkomen. Voeg vertrouwde publieke sleutels toe als je Cosign-handtekeningen verplicht stelt. Test een ondertekende en een niet-ondertekende digest voordat je het beleid breder toepast. Een index voor meerdere platformen en de bijbehorende manifesten hebben elk een eigen handtekening nodig. Zorg dat de sleutels en handtekeningen beschikbaar zijn op de locatie die de controle uitvoert.

## Bouwen en distribueren

Kies bij [Builds](/builds) een geconfigureerd project met een beschermde GitLab-branch. Een runner bouwt de Dockerfile met Buildah en gebruikt de commit-SHA als tag. Voor bouwen bij een Git-push is een webhook nodig. Vergelijk na afloop de digest in Arsenal. Een geslaagde CI-job bewijst op zichzelf niet dat het image in de gewenste repository staat.

Kies bij [Distributie](/distribution) een geconfigureerd OCI-doel om een image te kopiëren of gebruik Dragonfly Manager om de cache van peers vooraf te vullen. Start eenmalig of laat de taak bij een push uitvoeren. Controleer het resultaat in de taakgeschiedenis. Bij het kopiëren gaan de manifesten en blobs mee. Beheer handtekeningen, toegangsrechten en bewaartermijnen apart.

## Replicatievertraging overbruggen

Open [Overdrachten](/admin/monitoring/transfers) en vouw **Servers en replicatieabonnementen** uit. Registreer de ontvangende server, selecteer de lokale repository en kies **Uploads en periodieke controle**. Sla het abonnement op en plan ontbrekende bestanden in. Controleer per taak het pad, de peer en de voortgang. De bronchecksum hoort bij de huidige inhoud. Controleer de digest ook op het doel. Herstel bij een mislukte push de oorzaak en kies **Opnieuw proberen**.

Maak voor direct ophalen op de ontvangende locatie een remote Docker-repository die naar de publicerende registry verwijst. Vul in de routering van de lokale doelrepository de remote sleutel en de bronnaamruimte in, bijvoorbeeld `publisher-proxy/docker-hosted`. De gebruiker heeft leesrechten op beide repositories nodig. Configureer dit in één richting. Alleen bij ontbrekende inhoud vraagt Arsenal de andere locatie om het image. Gebruik een digest als tags kunnen veranderen. Een lokale verwijdering van een manifest blijft leidend.

Gebruik bestandsreplicatie voor gewone packages. Verwijderen en eigenschappen kopiëren werken alleen tussen lokale repositories op dezelfde instance. Een upload die aan de filters voldoet kan een overdracht starten. Plan daarnaast periodieke controles in.

## Onderhoud

Zet de registry via **Instellingen** tijdelijk op alleen-lezen. Controleer of downloaden nog werkt en hervat schrijven na het onderhoud. Meerdere actieve servers voor één registry hebben gedeelde opslag, dezelfde tenant, database en sleutels nodig. Twee locaties met elk een eigen database gebruiken replicatie. Tussen die locaties kan vertraging ontstaan.
