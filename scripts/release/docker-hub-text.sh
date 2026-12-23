#!/usr/bin/env bash
# The texts of the Docker Hub pages: deploy/docker-hub/<image>.md with the versions of a release
# filled in, so they always name the version that `latest` holds.
#
#   docker-hub-text.sh render <tag> <image>   prints the page of soulshale or soulshale-proxy
#   docker-hub-text.sh push <tag>             sets the short and the full text of both pages
#
# <tag> is a release tag (v<version>+mc<minecraft>). push needs DOCKERHUB_USERNAME and
# DOCKERHUB_TOKEN (an access token that may read, write and delete: Docker Hub asks for all three
# to change a text).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
api=https://hub.docker.com/v2

usage() { sed -n '2,11p' "$0" >&2; exit 2; }
[[ $# -ge 2 && "$2" =~ ^v([0-9][0-9A-Za-z.-]*)\+mc([0-9][0-9.]*)$ ]] || usage
version="${BASH_REMATCH[1]}" minecraft="${BASH_REMATCH[2]}"

render() {
    local text
    text="$(sed -e "s/{{version}}/$version/g" -e "s/{{minecraft}}/$minecraft/g" "$root/deploy/docker-hub/$1.md")"
    # Docker Hub cuts a page off at 25,000 bytes.
    if [[ "$text" == *'{{'* ]] || (($(wc -c <<< "$text") > 25000)); then
        echo "deploy/docker-hub/$1.md has an unknown placeholder or is too long" >&2
        return 1
    fi
    printf '%s\n' "$text"
}

# At most 100 bytes.
short() {
    case "$1" in
        soulshale) echo "Minecraft Java server in Rust. Aims to play exactly like Vanilla. Fast and light on memory." ;;
        soulshale-proxy) echo "Puts several Soulshale servers for Minecraft behind one address." ;;
    esac
}

case "$1" in
    render)
        [[ $# -eq 3 ]] || usage
        render "$3"
        ;;
    push)
        [[ $# -eq 2 ]] || usage
        # The token and the texts go through standard input, never through the arguments.
        token="$(jq -n '{identifier: env.DOCKERHUB_USERNAME, secret: env.DOCKERHUB_TOKEN}' \
            | curl -fsS --retry 3 --max-time 30 -H 'Content-Type: application/json' -d @- "$api/auth/token" \
            | jq -er .access_token)"
        [[ -z "${GITHUB_ACTIONS:-}" ]] || echo "::add-mask::$token"
        for image in soulshale soulshale-proxy; do
            text="$(render "$image")"
            jq -n --arg short "$(short "$image")" --arg text "$text" \
                '{description: $short, full_description: $text}' \
                | curl -fsS --retry 3 --max-time 30 -X PATCH -H 'Content-Type: application/json' \
                    -H @<(printf 'Authorization: Bearer %s' "$token") -d @- -o /dev/null \
                    "$api/repositories/$DOCKERHUB_USERNAME/$image"
            echo "Docker Hub text of $image: $version for Minecraft $minecraft"
        done
        ;;
    *) usage ;;
esac
