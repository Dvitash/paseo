# Sourced by paseo-omp before exec. Spark runs the launcher straight from the
# checkout. Cache by source, and publish atomically even on a cold parallel start.
prepare_guard() {
  local src="$here/paseo-omp-guard.c" cache="${XDG_CACHE_HOME:-$HOME/.cache}/paseo/omp-guard"
  local abi="$here/paseo-omp-syscall.S" digest lib tmp
  digest=$(set -o pipefail; cat "$src" "$abi" | sha256sum) || return 1
  lib="$cache/$HOSTTYPE-${digest%% *}.so"
  if [[ "$lib" == *[:[:space:]]* ]]; then
    echo "Paseo: LD_PRELOAD cannot use this cache path: $cache" >&2
    return 1
  fi
  if [[ ! -s "$lib" ]]; then
    mkdir -p -m 700 "$cache" || return 1
    tmp=$(mktemp "$cache/.build.XXXXXXXX") || return 1
    if ! cc -O2 -fPIC -shared -Wl,-z,now -o "$tmp" "$src" "$abi" || ! mv -f "$tmp" "$lib"; then
      rm -f "$tmp"
      return 1
    fi
  fi
  export PASEO_OMP_ROOT_PID=$$
  export LD_PRELOAD="$lib${LD_PRELOAD:+:$LD_PRELOAD}"
}
prepare_guard
