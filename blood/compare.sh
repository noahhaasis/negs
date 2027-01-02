#!/bin/sh
# Rust and Blood in turns: compare.sh <case> <w> <h> <rounds> <reps>. Run from the worktree root.
uptime
ref=blood/refs/$1; [ "$2" = 420 ] || ref=blood/refs/big-$1
for i in $(seq "$4"); do
  target/release/examples/blood_ref time "$1" "$2" "$3" data "$5" | sed 's/^/rust /'
  blood/build/spektra time-render data "$ref" "$5" | sed 's/^/blood /'
done
uptime
