#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'usage: %s <checkout-directory>\n' "$0" >&2
    exit 2
fi

destination="$1"
revision=acbc79ab767f62ce238b90d03425d1bc2438d48b
git clone --no-checkout -- https://github.com/CellScript-Labs/NovaSeal.git "$destination"
git -C "$destination" checkout --detach "$revision"
