#!/bin/sh
# compare_nef.sh <case> <nef> <ref-dir> <rounds> [rust binary]: 24 MP, Rust and Blood in turns.
uptime
rust=${5:-target/release/examples/blood_ref}
for i in $(seq "$4"); do
  "$rust" time "$1@$2" 0 0 data 1 | grep -v size | sed 's/^/rust /'
  blood/build/spektra time-render data "$3" 1 | sed 's/^/blood /'
done
uptime
