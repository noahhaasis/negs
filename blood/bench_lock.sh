#!/bin/sh
# Runs a timing command while no other agent times or builds a benchmark.
# The lock goes stale after 3 minutes, in case a holder was killed.
lock="$(cd "$(dirname "$0")" && pwd)/refs/.bench-lock"
until mkdir "$lock" 2>/dev/null; do
  [ -n "$(find "$lock" -maxdepth 0 -mmin +3 2>/dev/null)" ] && rmdir "$lock" 2>/dev/null
  sleep 1
done
trap 'rmdir "$lock" 2>/dev/null' EXIT INT TERM
"$@"
