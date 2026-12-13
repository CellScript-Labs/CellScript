#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'usage: %s <checkout-directory>\n' "$0" >&2
    exit 2
fi

destination="$1"
revision=daec24d8e5d4dc49d71834b3dc83f2bd8e796fa2
git clone --no-checkout -- https://github.com/CellScript-Labs/NovaSeal.git "$destination"
git -C "$destination" checkout --detach "$revision"
