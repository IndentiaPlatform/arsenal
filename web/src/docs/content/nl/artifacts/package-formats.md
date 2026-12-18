---
title: Pakketformaten en clients
description: De pakkettypen die Arsenal levert, en hoe je Maven, npm, pip, Docker, Helm, Go, Cargo, NuGet, Terraform en andere clients op een repository richt.
order: 4
---

# Pakketformaten en clients

Elke repository heeft één pakkettype. Deze pagina noemt de typen en laat zien hoe je de bijbehorende client instelt op de compatibiliteitsbackend. De native backend levert alleen generieke bestanden, container-images en modellen; zie [Bestanden op de native backend](/docs/artifacts/native-registry).

De snelste manier om deze fragmenten te krijgen met je eigen serveradres, repository en token al ingevuld is [Client instellen](/docs/getting-started/set-me-up). De voorbeelden hieronder gebruiken:

| Plaatshouder | Betekenis |
|---|---|
| `https://arsenal.example.com` | De basis-URL van je Arsenal. |
| `<repo>` | De sleutel van de repository. |
| `<user>` | Je gebruikersnaam. |
| `<TOKEN>` | Een toegangstoken. Maak er een in **Instellen** of met **Token genereren** in het gebruikersmenu. |

> **Let op:** Zet een token nooit in een bestand dat in versiebeheer terechtkomt. Bewaar het in de gebruikersconfiguratie van je client of laat het injecteren vanuit een secretsmanager.

## Pakkettypen

| Pakkettype | Fragmenten in Instellen | Uploaden in de webapp |
|---|---|---|
| Maven, Gradle | Maven en Gradle | Ja, met **Uploaden met Maven-coördinaten** |
| npm | npm | Ja |
| PyPI | pip en twine | Ja |
| Docker / OCI | Docker | Gebruik de Docker-client; zie [Containers](/docs/containers/index) |
| Helm | Helm | Ja |
| Go | Go | Ja |
| Cargo | Cargo | Ja |
| NuGet | .NET | Ja |
| Terraform | Terraform | Ja |
| Debian, RPM, Conda, CRAN, RubyGems, Conan | Alleen generiek | Ja |
| Ansible | Alleen generiek | Ja, met de indeling voor Ansible-collecties |
| Chef | Alleen generiek | Ja, met de indeling voor Chef-cookbooks |
| Generic | Generic | Ja |

De server heeft ook handlers voor formaten die de webapp niet kan aanmaken, zoals Composer, Pub, Hex, Swift, CocoaPods, Alpine, Pacman, Puppet, Bazel-modules, Git LFS, JetBrains-plug-ins, VS Code-extensies, Protobuf, Incus-images, agent-plug-ins en Hugging Face-modellen. Een beheerder maakt die repository's aan via de API. Hugging Face-repository's staan beschreven bij [Modellen](/docs/models/huggingface-repositories).

## Maven en Gradle

Stel één keer in, in `~/.m2/settings.xml`:

```xml
<settings>
  <servers>
    <server>
      <id><repo></id>
      <username><user></username>
      <password><TOKEN></password>
    </server>
  </servers>
</settings>
```

Haal op via de repository met een mirror:

```xml
<mirrors>
  <mirror>
    <id><repo></id>
    <mirrorOf>*</mirrorOf>
    <url>https://arsenal.example.com/artifactory/<repo></url>
  </mirror>
</mirrors>
```

Publiceer met `distributionManagement` in `pom.xml` en `mvn deploy`:

```xml
<distributionManagement>
  <repository>
    <id><repo></id>
    <url>https://arsenal.example.com/artifactory/<repo></url>
  </repository>
</distributionManagement>
```

Zet voor Gradle `arsenalUser=<user>` en `arsenalToken=<TOKEN>` in `~/.gradle/gradle.properties` en gebruik ze in `build.gradle`:

```groovy
repositories {
    maven {
        url = "https://arsenal.example.com/artifactory/<repo>"
        credentials {
            username = arsenalUser
            password = arsenalToken
        }
    }
}
```

Hetzelfde blok onder `publishing { repositories { ... } }` publiceert naar de repository.

## npm

`.npmrc`:

```ini
registry=https://arsenal.example.com/artifactory/api/npm/<repo>/
//arsenal.example.com/artifactory/api/npm/<repo>/:_authToken=<TOKEN>
```

```sh
npm install <package> --registry=https://arsenal.example.com/artifactory/api/npm/<repo>/
npm publish --registry=https://arsenal.example.com/artifactory/api/npm/<repo>/
```

Als de server er een levert, toont **Instellen** ook een variant `.npmrc (_auth)` voor oudere clients.

## PyPI

`pip.conf`:

```ini
[global]
index-url = https://<user>:<TOKEN>@arsenal.example.com/artifactory/api/pypi/<repo>/simple
```

`~/.pypirc` voor uploads met twine:

```ini
[distutils]
index-servers = <repo>

[<repo>]
repository = https://arsenal.example.com/artifactory/api/pypi/<repo>
username = <user>
password = <TOKEN>
```

```sh
pip install <package>
twine upload --repository <repo> dist/*
```

## Docker en OCI

```sh
echo '<TOKEN>' | docker login arsenal.example.com --username <user> --password-stdin
docker pull arsenal.example.com/<repo>/<image>:<tag>
docker tag <image>:<tag> arsenal.example.com/<repo>/<image>:<tag>
docker push arsenal.example.com/<repo>/<image>:<tag>
```

Zie [Containers](/docs/containers/index) voor tags, lagen en images voor meerdere architecturen.

## Helm

```sh
helm repo add <repo> https://arsenal.example.com/artifactory/api/helm/<repo> --username <user> --password <TOKEN>
helm repo update
helm install <release> <repo>/<chart>
curl -u <user>:<TOKEN> -T <chart>-<version>.tgz "https://arsenal.example.com/artifactory/<repo>/<chart>-<version>.tgz"
```

## Go

```sh
export GOPROXY="https://<user>:<TOKEN>@arsenal.example.com/artifactory/api/go/<repo>,direct"
export GONOSUMDB="<your module prefix>"
go get <module>@<version>
```

**Instellen** stelt voor publiceren het CLI-commando `jf go-publish <version> --server-id=arsenal` voor.

## Cargo

`~/.cargo/config.toml`:

```toml
[registries.<repo>]
index = "sparse+https://arsenal.example.com/artifactory/api/cargo/<repo>/index/"

[registry]
global-credential-providers = ["cargo:token"]
```

`~/.cargo/credentials.toml`:

```toml
[registries.<repo>]
token = "Bearer <TOKEN>"
```

```sh
cargo add <crate> --registry <repo>
cargo publish --registry <repo>
```

## NuGet

```sh
dotnet nuget add source https://arsenal.example.com/artifactory/api/nuget/v3/<repo>/index.json --name <repo> --username <user> --password <TOKEN> --store-password-in-clear-text
dotnet add package <package> --source <repo>
dotnet nuget push <package>.<version>.nupkg --source <repo> --api-key <user>:<TOKEN>
```

## Terraform

`~/.terraformrc`:

```hcl
credentials "arsenal.example.com" {
  token = "<TOKEN>"
}
```

Een module uit de repository gebruiken:

```hcl
module "<name>" {
  source  = "arsenal.example.com/<repo>__<namespace>/<name>/<provider>"
  version = "<version>"
}
```

**Instellen** stelt voor publiceren `jf tf p --namespace=<namespace> --provider=<provider> --tag=<version> --repo=<repo>` voor.

## Agent-plug-ins

```sh
export AGENT_PLUGINS_REGISTRY="https://arsenal.example.com/artifactory/api/agentplugins/<repo>"
export AGENT_PLUGINS_TOKEN="<TOKEN>"
curl -H "Authorization: Bearer <TOKEN>" -T <plugin>-<version>.zip "https://arsenal.example.com/artifactory/<repo>/<plugin>/<version>/<plugin>-<version>.zip"
```

## Generic en alle andere typen

**Instellen** geeft deze fragmenten voor Generic-repository's en voor elk type zonder eigen fragmenten. `~/.netrc`:

```text
machine arsenal.example.com
  login <user>
  password <TOKEN>
```

```sh
curl -u <user>:<TOKEN> -O "https://arsenal.example.com/artifactory/<repo>/<path>"
curl -u <user>:<TOKEN> -T <file> "https://arsenal.example.com/artifactory/<repo>/<path>/<file>"
```

## Eigen endpoints van andere formaten

De formaten hieronder hebben geen eigen fragmenten in **Instellen**. Hun clients praten met het eigen endpoint van de server voor dat formaat. Pakketclients mogen inloggen met HTTP Basic: je gebruikersnaam, met een token als wachtwoord.

| Formaat | Repository-URL voor de client | Voorbeeld |
|---|---|---|
| Debian | `https://arsenal.example.com/debian/<repo>` | `deb https://arsenal.example.com/debian/<repo> <distribution> <component>` in een APT-bronnenlijst. De ondertekeningssleutel staat op `dists/<distribution>/gpg-key.asc`. |
| RPM | `https://arsenal.example.com/rpm/<repo>` | `baseurl=https://arsenal.example.com/rpm/<repo>` in een `.repo`-bestand; de sleutel staat op `repodata/repomd.xml.key`. Upload met `curl -T <file>.rpm` naar `.../rpm/<repo>/packages/<file>.rpm`. |
| Conda | `https://arsenal.example.com/conda/<repo>` | `conda install -c https://arsenal.example.com/conda/<repo> <package>` |
| CRAN | `https://arsenal.example.com/cran/<repo>` | `install.packages("<package>", repos = "https://arsenal.example.com/cran/<repo>")` |
| RubyGems | `https://arsenal.example.com/gems/<repo>` | `gem install <gem> --source https://arsenal.example.com/gems/<repo>` en `gem push <gem>.gem --host https://arsenal.example.com/gems/<repo>` |
| Conan | `https://arsenal.example.com/conan/<repo>` | `conan remote add arsenal https://arsenal.example.com/conan/<repo>` |
| Ansible | `https://arsenal.example.com/ansible/<repo>/` | `ansible-galaxy collection install <namespace>.<name> -s https://arsenal.example.com/ansible/<repo>/` |
| Chef | `https://arsenal.example.com/chef/<repo>` | Een API in Supermarket-stijl; upload cookbooks met het venster **Uploaden…**. |

## Het CLI-fragment

Elke repository in **Instellen** krijgt ook een fragment **CLI** dat deze server onder de naam `arsenal` registreert:

```sh
jf c add arsenal --url=https://arsenal.example.com --user=<user> --access-token=<TOKEN> --interactive=false
```
