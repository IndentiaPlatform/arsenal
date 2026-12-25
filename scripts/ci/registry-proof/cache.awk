# Parse Buildah's single-stage log. The remote fetch and the resulting hit
# must both belong to the same dependency RUN, never an adjacent COPY or ENV.
function hex64(s) {
    return length(s) == 64 && s ~ /^[0-9a-f]+$/
}

function fail(message) {
    print "Registry proof: " message > "/dev/stderr"
    error = 1
}

{ sub(/\r$/, "") }

/^STEP [0-9]+(\/[0-9]+)?: / {
    install = $0 ~ /: RUN update-ca-certificates([[:space:]]|$)/ && $0 ~ /[[:space:]]pip[[:space:]]/
    source = $0 ~ /: COPY ci\/verify\.py[[:space:]]/
    verify = $0 ~ /: RUN python \/opt\/proof\/verify\.py([[:space:]]|$)/
    if (install) installs++
    if (source) copies++
    if (verify) checks++
    next
}

install && /^--> Cache pulled from remote / {
    prefix = "--> Cache pulled from remote " repo ":"
    tail = substr($0, length(prefix) + 1)
    n = split(tail, tags, ":")
    if (index($0, prefix) != 1 || !hex64(tags[1]) || n > 2 || (n == 2 && tags[2] != tags[1])) {
        fail("dependency layer came from an unexpected remote")
    }
    remote++
}

install && /^--> Using cache / {
    if (remote != 1 || NF != 4 || !hex64($4)) fail("local or unconfirmed dependency cache hit")
    used++
}

install && /^--> Pushing cache / {
    prefix = "--> Pushing cache [" repo "]:"
    if (index($0, prefix) == 1 && hex64(substr($0, length(prefix) + 1))) pushed++
}

install && /^ARSENAL_PROOF_OK$/ { ran++ }

mode == "changed" && (source || verify) && /^--> (Using cache|Cache pulled from remote) / {
    fail("changed source reused a stale layer")
}

verify && $0 == marker { changed++ }
verify && /^ARSENAL_PROOF_OK$/ { verified++ }

END {
    if (installs != 1) fail("expected exactly one package-install RUN")
    warm = remote == 1 && used == 1 && !ran
    if (!warm && !(mode == "publish" && !remote && !used && pushed == 1)) {
        fail("missing remote hit on the dependency RUN or cold publication")
    }
    if (mode == "changed" && (copies != 1 || checks != 1 || changed != 1 || verified != 1)) {
        fail("changed source was not rebuilt and executed")
    }
    if (error) exit 1
    print warm ? "Dependency RUN reused the expected remote cache" : "Dependency RUN published a cold cache"
}
