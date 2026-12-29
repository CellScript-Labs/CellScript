#!/usr/bin/env bash
# First-party, disposable-node evidence for the original DeFi roadmap.
# Run from a clean checkout. Never overwrite an observation or widen a limit.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${CELLSCRIPT_FINANCE_ROADMAP:?absolute fresh evidence directory}"
: "${CELLSCRIPT_CKB_REPO:?pinned CKB repository}"
: "${CKB_BIN:?pinned CKB executable}"
: "${CELLSCRIPT_FINANCE_BIP340_ELF:?pinned signed-intent verifier}"
out="$CELLSCRIPT_FINANCE_ROADMAP"
bin="${FINANCE_BIN_DIR:-$PWD/target/debug}"
tools="$bin/cellscript-tools"
if [[ "$out" != /* || "$bin" != /* || -n "$(git status --porcelain)" ]]; then
    echo "Use absolute paths and a clean candidate checkout" >&2
    exit 1
fi
mkdir -p "$out"

# The command count, exact case order and numeric limits in the three
# historical files are immutable. Only a separate pilot supplies identities.
run_node() {
    local lane="$1" mode="$2" dest="$3"
    shift 3
    [[ ! -e "$dest" ]]
    "$bin/examples/finance_node" --lane "$lane" --artifact-assurance "$mode" \
        --ckb-repo "$CELLSCRIPT_CKB_REPO" --ckb-bin "$CKB_BIN" --cellc "$bin/cellc" \
        --run-dir "$dest" "$@" > "$dest.log" 2>&1
}
pilot() {
    mkdir "$out/pilot"
    for lane in operations complete-c4 complete; do
        run_node "$lane" compiled "$out/pilot/$lane-compiled"
    done
    cargo test --locked -p cellscript --test finance_roadmap freeze_candidate_identities_without_changing_limits -- --ignored --exact
}
pair() {
    local id="$1" lane="$1" seed="" mode dest
    local -a args=()
    case "$id" in
        *-8231|*-4410178)
            lane="${id%-*}"
            seed="${id##*-}"
            args+=("--${lane%%-*}-campaign-seed" "$seed") ;;
        operations) args+=(--operations-limits "$out/limits/recovery.json") ;;
        complete-c4) args+=(--whole-operation-limits "$out/limits/whole-operation.json") ;;
        complete) args+=(--resource-limits "$out/limits/resource.json") ;;
        complete-second)
            lane=complete
            args+=(--profile second --fee-bps 50 --pool-nonce 2 --reserve-a 200000 --reserve-b 600000
                --resource-limits "$out/limits/resource.json") ;;
        signed-*|wallet-deadlines) args+=(--bip340-elf "$CELLSCRIPT_FINANCE_BIP340_ELF") ;;
    esac
    for mode in compiled independent; do
        dest="$out/$id-$mode"
        run_node "$lane" "$mode" "$dest" "${args[@]}"
        case "$lane" in
            claim-native-route|concentrated-ordered-batch|route-hook-*|concentrated-mixed-extension-*|concentrated-multi-position-batch*)
                "$CKB_BIN" -C "$dest/ckb-node" export --target - > "$dest/chain-export.jsonl" ;;
        esac
    done
    qualify "$id" "$lane" > "$out/$id.check" 2>&1
    sha256sum "$out/$id-"{compiled,independent}/finance-node-report.json "$out/$id.check" > "$out/$id.passed"
}
qualify() {
    local id="$1" lane="$2" checker
    local -a args=("$out/$1-compiled" "$out/$1-independent" --cellc "$bin/cellc")
    case "$lane" in
        claim-swap-batch|mixed-claim-swap|concentrated-claim-batch) checker=check-finance-claim-swap-assurance ;;
        temporal|inventory-liquidity|native-settlement) return 0 ;; # Checked by the node harness and paired inventory.
        hook-lifecycle-*) return 0 ;; # Compare both delivery designs below.
        work-order-recipe) checker=check-work-order-recipe-assurance ;;
        native-pool-storage) checker=check-finance-native-storage-assurance ;;
        native-pool-*retirement) checker=check-finance-native-retirement-assurance ;;
        concentrated-*-claims) checker=check-finance-fee-assurance; args+=(--require-live-claims) ;;
        fee-treasury|fee-extension|concentrated-governed-fees|concentrated-*-treasury|concentrated-extension-*|concentrated-claim-extension-*)
            checker=check-finance-fee-assurance ;;
        signed-*|concentrated-ordered-batch|concentrated-delegated-payment) checker=check-finance-delegated-settlement-assurance ;;
        wallet-deadlines) checker=check-finance-wallet-deadline-assurance ;;
        inventory-*) checker=check-finance-inventory-assurance ;;
        concentrated-credit-forfeiture) checker=check-finance-forfeiture-assurance ;;
        concentrated-pool|concentrated-unified)
            checker=check-finance-tick-recovery
            args+=(--require-position-fee-quotes --require-price-checkpoints) ;;
        concentrated-position-migration-*) checker=check-finance-migration-assurance ;;
        concentrated-observation-*|mixed-pool-*) return 0 ;; # Four directories checked together below.
        *) checker=check-finance-solvency; args+=(--output "$out/$id-solvency.json") ;;
    esac
    "$tools" "$checker" "${args[@]}"
}
compare_four() {
    "$tools" "$1" --split-developer "$out/$2-compiled" --split-architect "$out/$2-independent" \
        --unified-developer "$out/$3-compiled" --unified-architect "$out/$3-independent" --cellc "$bin/cellc"
}
compare_delivery() {
    "$tools" "$1" "$out/$2-compiled" "$out/$2-independent" "$out/$3-compiled" "$out/$3-independent" --cellc "$bin/cellc"
}
compare() {
    local seed hex design family
    compare_four check-finance-observation-assurance concentrated-observation-split concentrated-observation-unified
    for design in mixed-pool-route mixed-pool-split-route; do
        compare_four check-finance-route-assurance "$design" "$design-unified"
    done
    compare_delivery compare-finance-route-hook route-hook-child route-hook-receipt
    compare_delivery compare-finance-concentrated-extension concentrated-mixed-extension-type concentrated-mixed-extension-child
    compare_delivery compare-finance-ordered-batch-architectures concentrated-multi-position-batch concentrated-multi-position-batch-replay
    compare_delivery compare-finance-hook-lifecycle hook-lifecycle-type hook-lifecycle-child
    for family in treasury claims; do
        compare_delivery compare-finance-concentrated-custody "concentrated-protocol-$family" "concentrated-independent-$family"
    done
    for family in extension extension-pair claim-extension; do
        compare_delivery compare-finance-concentrated-extension "concentrated-$family-type" "concentrated-$family-child"
    done
    "$tools" check-finance-native-retirement-architectures \
        --staged-developer "$out/native-pool-retirement-compiled" --staged-architect "$out/native-pool-retirement-independent" \
        --atomic-developer "$out/native-pool-atomic-retirement-compiled" --atomic-architect "$out/native-pool-atomic-retirement-independent" \
        --cellc "$bin/cellc"
    for seed in 8231 4410178; do
        printf -v hex '%016x' "$seed"
        "$tools" compare-finance-range-campaign "$out/range-campaign-split-$seed-solvency.json" \
            "$out/range-campaign-unified-$seed-solvency.json" "target/finance-concentrated-campaign/$hex/split/campaign.json" \
            --output "$out/range-$seed.json"
        "$tools" compare-finance-extension-campaign "$out/extension-campaign-child-$seed-solvency.json" \
            "$out/extension-campaign-type-$seed-solvency.json" --output "$out/extension-$seed.json"
        for family in route migration; do
            "$tools" "compare-finance-$family-campaign" "$out/$family-campaign-split-$seed-solvency.json" \
                "$out/$family-campaign-unified-$seed-solvency.json" --output "$out/$family-$seed.json"
        done
    done
}
lanes() {
    printf '%s\n' operations complete-c4 complete complete-second \
        claim-native-route concentrated-ordered-batch route-hook-{child,receipt} \
        concentrated-mixed-extension-{type,child} concentrated-multi-position-batch{,-replay} \
        concentrated-observation-{split,unified} concentrated-{pool,unified} \
        mixed-pool-{route,split-route}{,-unified} split-route pool-route fee-tiers lp-portfolio \
        liquidity-migration authorized-pool-migration concentrated-position-migration-{split,unified} \
        concentrated-funded-genesis concentrated-{delegated-payment,credit-forfeiture} \
        claim-swap-batch mixed-claim-swap native-mixed-{claim-swap,claim-sweep,sweep-recovery} \
        backed-claims native-pool inventory-{return-deltas,deferred-rebates,permission-updates,shares} \
        signed-{intent,batch-intent,claim-intent,native-claim-intent,position-intent} wallet-deadlines \
        native-claim-campaign-{8231,4410178} \
        {range,route,migration}-campaign-{split,unified}-{8231,4410178} extension-campaign-{type,child}-{8231,4410178} \
        temporal work-order-recipe concentrated-claim-batch native-pool-{storage,retirement,atomic-retirement} \
        hook-lifecycle-{type,child} inventory-{settlement,liquidity} native-settlement fee-{treasury,extension} \
        concentrated-governed-fees concentrated-{protocol,independent}-{treasury,claims} \
        concentrated-{extension,extension-pair,claim-extension}-{type,child}
}

validate() {
    local id
    while read -r id; do
        [[ -s "$out/$id-compiled/finance-node-report.json" && -s "$out/$id-independent/finance-node-report.json" ]]
        [[ -e "$out/$id.passed" ]] || { echo "Missing paired qualification for $id" >&2; exit 1; }
        sha256sum -c "$out/$id.passed"
    done < <(lanes)
    compare > "$out/comparisons.log" 2>&1
    cargo test --locked -p cellscript --test finance_roadmap bind_roadmap_receipts_to_the_same_candidate -- --ignored --exact
    CELLSCRIPT_FINANCE_NODE_COST_RUNS="$out/cost-request.json" \
        cargo test --locked -p cellscript --test finance_node_costs -- --ignored --nocapture
}

case "${1:-}" in
    lanes) lanes ;;
    pilot) pilot ;;
    pair)
        lanes | grep -Fxq -- "${2:?lane required}" || exit 2
        pair "$2" ;;
    validate) validate ;;
    *) echo "Expected lanes, pilot, pair LANE or validate" >&2; exit 2 ;;
esac
