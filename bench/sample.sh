#!/usr/bin/env bash
# Sample resources every second until killed:
#   <prefix>.cgroup.tsv  container CPU (cgroup usage_usec) and memory.current
#   <prefix>.procs.tsv   RSS of every process in the server container
# Usage: sample.sh <prefix> <container>...   (the server is $BENCH_SERVER)
set -uo pipefail
source "$(dirname "$0")/lib.sh"
prefix=$1
shift
printf 'epoch\tcontainer\tcpu_usec\tmem_bytes\n' >"$prefix.cgroup.tsv"
printf 'epoch\tpid\trss_kb\tcommand\n' >"$prefix.procs.tsv"
declare -A dir
while true; do
  now=$(date +%s.%N)
  for c in "$@"; do
    if [[ -z "${dir[$c]:-}" ]]; then
      id=$(docker inspect -f '{{.Id}}' "$c" 2>/dev/null) || continue
      dir[$c]=/sys/fs/cgroup/system.slice/docker-$id.scope
    fi
    [[ -r "${dir[$c]}/cpu.stat" ]] || { unset "dir[$c]"; continue; }
    usec=$(awk '$1=="usage_usec"{print $2}' "${dir[$c]}/cpu.stat")
    printf '%s\t%s\t%s\t%s\n' "$now" "$c" "$usec" "$(cat "${dir[$c]}/memory.current")" >>"$prefix.cgroup.tsv"
  done
  docker top "$BENCH_SERVER" -eo pid,rss,args 2>/dev/null | awk -v t="$now" 'NR>1{pid=$1; rss=$2; $1=$2=""; sub(/^ +/,""); print t"\t"pid"\t"rss"\t"$0}' >>"$prefix.procs.tsv"
  sleep 1
done
