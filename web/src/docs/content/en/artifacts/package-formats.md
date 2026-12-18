---
title: Package formats and clients
description: The package types Arsenal serves, and how to point Maven, npm, pip, Docker, Helm, Go, Cargo, NuGet, Terraform and other clients at a repository.
order: 4
---

# Package formats and clients

Each repository has one package type. This page lists the types and shows how to configure the matching client on the compatibility backend. The native backend serves generic files, container images and models only; see [Files on the native backend](/docs/artifacts/native-registry).

The quickest way to get these snippets with your own server address, repository and token filled in is [Set me up](/docs/getting-started/set-me-up). The examples below use:

| Placeholder | Meaning |
|---|---|
| `https://arsenal.example.com` | Your Arsenal base URL. |
| `<repo>` | The repository key. |
| `<user>` | Your username. |
| `<TOKEN>` | An access token. Generate one in **Set me up** or with **Generate token** in the user menu. |

> **Note:** Never put a token in a file that is committed to version control. Keep it in your client's user configuration or inject it from a secret store.

## Package types

| Package type | Set me up snippets | Upload in the web app |
|---|---|---|
| Maven, Gradle | Maven and Gradle | Yes, with **Deploy by Maven coordinates** |
| npm | npm | Yes |
| PyPI | pip and twine | Yes |
| Docker / OCI | Docker | Use the Docker client; see [Containers](/docs/containers/index) |
| Helm | Helm | Yes |
| Go | Go | Yes |
| Cargo | Cargo | Yes |
| NuGet | .NET | Yes |
| Terraform | Terraform | Yes |
| Debian, RPM, Conda, CRAN, RubyGems, Conan | Generic only | Yes |
| Ansible | Generic only | Yes, with the Ansible collection layout |
| Chef | Generic only | Yes, with the Chef cookbook layout |
| Generic | Generic | Yes |

The server also has handlers for formats the web app cannot create, such as Composer, Pub, Hex, Swift, CocoaPods, Alpine, Pacman, Puppet, Bazel modules, Git LFS, JetBrains plugins, VS Code extensions, Protobuf, Incus images, agent plugins and Hugging Face models. An administrator creates those repositories through the API. Hugging Face repositories are described in [Models](/docs/models/huggingface-repositories).

## Maven and Gradle

Configure once in `~/.m2/settings.xml`:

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

Resolve through the repository with a mirror:

```xml
<mirrors>
  <mirror>
    <id><repo></id>
    <mirrorOf>*</mirrorOf>
    <url>https://arsenal.example.com/artifactory/<repo></url>
  </mirror>
</mirrors>
```

Deploy with `distributionManagement` in `pom.xml` and `mvn deploy`:

```xml
<distributionManagement>
  <repository>
    <id><repo></id>
    <url>https://arsenal.example.com/artifactory/<repo></url>
  </repository>
</distributionManagement>
```

For Gradle, put `arsenalUser=<user>` and `arsenalToken=<TOKEN>` in `~/.gradle/gradle.properties` and use them in `build.gradle`:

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

The same block under `publishing { repositories { ... } }` publishes to the repository.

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

When the server provides one, **Set me up** also shows a `.npmrc (_auth)` variant for older clients.

## PyPI

`pip.conf`:

```ini
[global]
index-url = https://<user>:<TOKEN>@arsenal.example.com/artifactory/api/pypi/<repo>/simple
```

`~/.pypirc` for uploads with twine:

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

## Docker and OCI

```sh
echo '<TOKEN>' | docker login arsenal.example.com --username <user> --password-stdin
docker pull arsenal.example.com/<repo>/<image>:<tag>
docker tag <image>:<tag> arsenal.example.com/<repo>/<image>:<tag>
docker push arsenal.example.com/<repo>/<image>:<tag>
```

See [Containers](/docs/containers/index) for tags, layers and multi-architecture images.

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

**Set me up** suggests the CLI command `jf go-publish <version> --server-id=arsenal` for publishing.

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

Use a module from the repository:

```hcl
module "<name>" {
  source  = "arsenal.example.com/<repo>__<namespace>/<name>/<provider>"
  version = "<version>"
}
```

**Set me up** suggests `jf tf p --namespace=<namespace> --provider=<provider> --tag=<version> --repo=<repo>` for publishing.

## Agent plugins

```sh
export AGENT_PLUGINS_REGISTRY="https://arsenal.example.com/artifactory/api/agentplugins/<repo>"
export AGENT_PLUGINS_TOKEN="<TOKEN>"
curl -H "Authorization: Bearer <TOKEN>" -T <plugin>-<version>.zip "https://arsenal.example.com/artifactory/<repo>/<plugin>/<version>/<plugin>-<version>.zip"
```

## Generic and every other type

**Set me up** gives these snippets for Generic repositories and for every type without its own snippets. `~/.netrc`:

```text
machine arsenal.example.com
  login <user>
  password <TOKEN>
```

```sh
curl -u <user>:<TOKEN> -O "https://arsenal.example.com/artifactory/<repo>/<path>"
curl -u <user>:<TOKEN> -T <file> "https://arsenal.example.com/artifactory/<repo>/<path>/<file>"
```

## Native endpoints of other formats

The formats below have no dedicated **Set me up** snippets. Their clients talk to the server's own endpoint for the format. Package clients may sign in with HTTP Basic: your username, with a token as the password.

| Format | Repository URL for the client | Example |
|---|---|---|
| Debian | `https://arsenal.example.com/debian/<repo>` | `deb https://arsenal.example.com/debian/<repo> <distribution> <component>` in an APT source list. The signing key is at `dists/<distribution>/gpg-key.asc`. |
| RPM | `https://arsenal.example.com/rpm/<repo>` | `baseurl=https://arsenal.example.com/rpm/<repo>` in a `.repo` file; the key is at `repodata/repomd.xml.key`. Upload with `curl -T <file>.rpm` to `.../rpm/<repo>/packages/<file>.rpm`. |
| Conda | `https://arsenal.example.com/conda/<repo>` | `conda install -c https://arsenal.example.com/conda/<repo> <package>` |
| CRAN | `https://arsenal.example.com/cran/<repo>` | `install.packages("<package>", repos = "https://arsenal.example.com/cran/<repo>")` |
| RubyGems | `https://arsenal.example.com/gems/<repo>` | `gem install <gem> --source https://arsenal.example.com/gems/<repo>` and `gem push <gem>.gem --host https://arsenal.example.com/gems/<repo>` |
| Conan | `https://arsenal.example.com/conan/<repo>` | `conan remote add arsenal https://arsenal.example.com/conan/<repo>` |
| Ansible | `https://arsenal.example.com/ansible/<repo>/` | `ansible-galaxy collection install <namespace>.<name> -s https://arsenal.example.com/ansible/<repo>/` |
| Chef | `https://arsenal.example.com/chef/<repo>` | A Supermarket-style API; upload cookbooks with the **Deploy…** dialog. |

## The CLI snippet

Every repository in **Set me up** also gets a **CLI** snippet that registers this server under the name `arsenal`:

```sh
jf c add arsenal --url=https://arsenal.example.com --user=<user> --access-token=<TOKEN> --interactive=false
```
