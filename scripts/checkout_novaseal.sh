#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'usage: %s <checkout-directory>\n' "$0" >&2
    exit 2
fi

destination="$1"
pin="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/novaseal_pin.json"
if [[ ! -f "$pin" ]]; then
    printf 'missing NovaSeal pin file: %s\n' "$pin" >&2
    exit 1
fi
pin_field() {
    local value
    value="$(sed -nE "s/^.*\"$1\"[[:space:]]*:[[:space:]]*\"([^\"]*)\".*$/\1/p" "$pin" | head -n 1)"
    if [[ -z "$value" ]]; then
        printf 'NovaSeal pin file %s does not state %s\n' "$pin" "$1" >&2
        exit 1
    fi
    printf '%s' "$value"
}
repository="$(pin_field repository)"
revision="$(pin_field revision)"
if [[ ! "$repository" =~ ^https://github\.com/CellScript-Labs/[A-Za-z0-9._-]+\.git$ ]]; then
    printf 'NovaSeal pin file %s must state an HTTPS CellScript-Labs repository, found %s\n' "$pin" "$repository" >&2
    exit 1
fi
if [[ ! "$revision" =~ ^[0-9a-f]{40}$ ]]; then
    printf 'NovaSeal pin file %s must state a full 40-hex revision, found %s\n' "$pin" "$revision" >&2
    exit 1
fi
git clone --no-checkout -- "$repository" "$destination"
git -C "$destination" checkout --detach "$revision"
