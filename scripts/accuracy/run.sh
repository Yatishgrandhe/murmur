#!/bin/sh
# Runs the benchmark: every model in MODELS_DIR on every clip in the manifest, ROUNDS times round, writing raw
# output to RESULTS_DIR/<model>__r<k>.txt (and .time with peak memory). Needs the clips built (see docs/accuracy.md)
# and a release build of the eval test. Models run one after another and the order rotates each round, so
# other programs using the GPU affect every model alike.
#   scripts/accuracy/run.sh DATA_DIR MODELS_DIR RESULTS_DIR [ROUNDS]
# SMALL_TUNES lists the settings tried on the bundled model; every other model runs the default only.
set -e
DATA=$1; MODELS=$2; OUT=$3; ROUNDS=${4:-3}
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd)
BUNDLED=${BUNDLED:-ggml-small.en-q5_1}
SMALL_TUNES=${SMALL_TUNES:-"default~;noprompt~prompt=off;beam3~beam=3;beam5~beam=5;ctxfull~ctx=full;tinc0~tinc=0"}
mkdir -p "$OUT"
python3 -I - "$HERE/manifest.json" "$DATA" "$OUT/set.json" <<'PY'
import json, os, sys
man, data, out = sys.argv[1:]
json.dump([{"wav": os.path.join(data, m["wav"])} for m in json.load(open(man))], open(out, "w"))
PY
VOCAB=$(python3 -I -c "import json,sys; print(','.join(json.load(open(sys.argv[1]))['vocab']))" "$HERE/synthetic_lines.json")
# BIN: a copy of the release test binary, built with `cargo test --release --lib --no-run` (the executable it prints).
# Copy it out of the target folder first: other builds can replace it there.
: "${BIN:?set BIN to the copied test binary}"
echo "binary: $BIN"
LIST=$(ls "$MODELS" | sed -n 's/^\(ggml-.*\)\.bin$/\1/p')
r=1
while [ "$r" -le "$ROUNDS" ]; do
  # rotate the order each round
  ORDER=$(echo "$LIST" | awk -v r="$r" '{a[NR]=$0} END {for (i=0;i<NR;i++) print a[((i+r-1)%NR)+1]}')
  for m in $ORDER; do
    f="$OUT/${m#ggml-}__r$r"
    [ -s "$f.txt" ] && continue
    tunes="default~"; [ "$m" = "$BUNDLED" ] && tunes=$SMALL_TUNES
    echo "round $r: $m"
    MURMUR_MODEL="$MODELS/$m.bin" MURMUR_EVAL="$OUT/set.json" MURMUR_TUNES="$tunes" MURMUR_VOCAB="$VOCAB" \
      /usr/bin/time -l -o "$f.time" "$BIN" local_stt::eval::eval --ignored --nocapture --exact > "$f.tmp" 2>/dev/null
    mv "$f.tmp" "$f.txt"
  done
  r=$((r+1))
done
