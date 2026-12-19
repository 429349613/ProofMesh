#!/usr/bin/env bash
# Run against the four reviewed sibling checkouts, without a running PM Host.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=${1:-"$here/../../.."}
root=$(cd -- "$root" && pwd)
while read -r commit name; do
  if [[ $(git -C "$root/$name" rev-parse HEAD) != "$commit" ]]; then
    echo "Unexpected revision for $name. See revisions.txt." >&2
    exit 1
  fi
done < "$here/revisions.txt"

v="$root/ProofMesh-Verifier"
adapter="$root/ProofMesh-Adapter-Goldbach"
run_preview() {
  cargo run --quiet --locked --manifest-path "$1/Cargo.toml"
}

for name in ProofMesh-Bench-725 ProofMesh-Bench-Lean4; do
  bench="$root/$name"
  req="$bench/examples/request.json"
  id=$(jq -er '.bench_id' "$bench/bench.json")
  jq -e --slurpfile m "$bench/bench.json" '
    . as $r | $m[0] as $b |
    $r.project_id == "demo" and $r.schema_version == 1 and
    $r.schema_version == $b.schema_version and
    $r.bench_id == $b.bench_id and $r.manifest_version == $b.version and
    any($b.delivery_kinds[]; .auto_verify_capability == $r.capability and
      .auto_accept_on_verify_pass == false)
  ' "$req" >/dev/null
  cmp "$req" "$v/examples/$id.json"
  digest=$(printf %s "$id" | sha256sum | cut -d' ' -f1)
  jq -e --arg expected "$digest" '.content_sha256 == $expected' "$req" >/dev/null
  run_preview "$v" < "$req" | jq -e --slurpfile req "$req" '
    .request == $req[0] and .mode == "offline" and
    .execution == "not_run" and has("verdict") and .verdict == null
  ' >/dev/null
  if jq '.work_version = 0' "$req" | run_preview "$v" >/dev/null 2>&1; then
    echo "Accepted an invalid version for $id" >&2
    exit 1
  fi
  echo "$id request OK"
done

event="$adapter/examples/event.json"
run_preview "$adapter" < "$event" | jq -e '
  .mode == "offline" and .action == "needs_recheck" and .submitted == false
' >/dev/null
jq '.root = false' "$event" | run_preview "$adapter" | jq -e '
  .action == "ignore" and .submitted == false
' >/dev/null
echo 'Adapter preview OK'
