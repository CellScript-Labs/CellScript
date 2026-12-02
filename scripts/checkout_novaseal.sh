#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'usage: %s <checkout-directory>\n' "$0" >&2
    exit 2
fi

destination="$1"
revision=611b104f3b9a5749e6247c6c6cd2f79ecb265a4c
git clone --no-checkout -- https://github.com/CellScript-Labs/NovaSeal.git "$destination"
git -C "$destination" checkout --detach "$revision"
